package dev.voxloop.android

import android.Manifest
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Message
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import android.view.LayoutInflater
import android.view.View
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.button.MaterialButton
import com.google.android.material.button.MaterialButtonToggleGroup
import com.google.android.material.switchmaterial.SwitchMaterial
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicBoolean

class MainActivity : AppCompatActivity() {

    private lateinit var prefs: VoxLoopPrefs
    private val apiClient = VoxLoopApiClient()

    private lateinit var rootContainer: LinearLayout
    private lateinit var btnHandsFreeToggle: LinearLayout
    private lateinit var viewConnDot: View
    private lateinit var micLevelBar: MicLevelBarView
    private lateinit var tvListenStatus: TextView
    private lateinit var tvListenSubtitle: TextView
    private lateinit var btnQuickStopCancel: TextView
    private lateinit var btnBubbleToggle: View
    private lateinit var ivBubbleToggle: ImageView
    private lateinit var btnSettings: View
    private lateinit var viewSettingsBadge: View
    private lateinit var pinnedSessionBar: View
    private lateinit var tvPinnedSessionLabel: TextView
    private lateinit var btnUnpinSession: TextView
    private lateinit var webView: WebView
    private lateinit var setupContainer: View
    private lateinit var etSetupServerUrl: EditText
    private lateinit var etSetupToken: EditText
    private lateinit var tvSetupError: TextView
    private lateinit var btnSetupConnect: MaterialButton

    private var loadedServerUrl: String = ""
    private var webViewPageLoaded: Boolean = false
    private var pendingSharedAttachmentJson: String? = null
    private var lastDispatchedChatSwitchSeq: Long = 0L
    private var lastDispatchedNativeState: NativeBridgeStateSnapshot? = null
    private var settingsDialog: BottomSheetDialog? = null
    private var settingsSheetView: View? = null
    private var suppressBubbleSwitchListener = false
    private var pendingEnableListeningAfterMicGrant = false
    private var pendingEnableBubbleAfterMicGrant = false
    private val webMicActiveRequested = AtomicBoolean(false)

    private val requestMicLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        refreshPermissionUi()
        val wantListening = pendingEnableListeningAfterMicGrant
        val wantBubble = pendingEnableBubbleAfterMicGrant
        pendingEnableListeningAfterMicGrant = false
        pendingEnableBubbleAfterMicGrant = false

        if (granted) {
            if (wantListening) {
                prefs.alwaysListening = true
                if (prefs.isConfigured()) {
                    VoxLoopForegroundService.setListening(this, true)
                }
            }
            if (wantBubble) {
                prefs.floatingBubbleEnabled = true
                prefs.backgroundServiceEnabled = true
                if (!Settings.canDrawOverlays(this)) {
                    requestOverlayPermission()
                } else if (prefs.isConfigured()) {
                    VoxLoopForegroundService.setFloatingBubble(this, true)
                }
            }
        } else if (wantListening || wantBubble) {
            if (wantBubble) {
                prefs.floatingBubbleEnabled = false
            }
            Toast.makeText(
                this,
                "Microphone permission is required for voice capture.",
                Toast.LENGTH_SHORT,
            ).show()
        }
        notifyWebViewNativeSettingsChanged()
    }

    private val requestNotifLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {
        refreshPermissionUi()
        notifyWebViewNativeSettingsChanged()
    }

    private val openScreenshotFolderLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val treeUri = if (result.resultCode == RESULT_OK) result.data?.data else null
        if (treeUri != null) {
            val previousUriStr = prefs.screenshotFolderUri
            if (previousUriStr.isNotBlank() && previousUriStr != treeUri.toString()) {
                runCatching {
                    contentResolver.releasePersistableUriPermission(
                        Uri.parse(previousUriStr),
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                }
            }
            val persisted = runCatching {
                contentResolver.takePersistableUriPermission(
                    treeUri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
                true
            }.onFailure { err ->
                Log.w("MainActivity", "Failed to persist screenshot folder permission", err)
            }.getOrDefault(false)

            if (persisted) {
                prefs.screenshotFolderUri = treeUri.toString()
                Toast.makeText(
                    this,
                    "Screenshots folder linked! Tap 📷 or say 'attach screenshot'.",
                    Toast.LENGTH_LONG,
                ).show()
            } else {
                Toast.makeText(
                    this,
                    "Couldn't keep access to that folder. Please pick your Screenshots folder again.",
                    Toast.LENGTH_LONG,
                ).show()
            }
        }
        refreshPermissionUi()
        notifyWebViewNativeSettingsChanged()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        CrashReporter.install(this)
        setContentView(R.layout.activity_main)

        prefs = VoxLoopPrefs(this)
        if (VoxLoopStateBus.state.value.pinnedPeer == null && prefs.pinnedPeer.isNotBlank()) {
            val peer = prefs.pinnedPeer
            val label = prefs.pinnedLabel.ifBlank { peer }
            val source = prefs.pinnedSource.takeIf { it.isNotBlank() }
            VoxLoopStateBus.update { st ->
                if (st.pinnedPeer == null) {
                    st.copy(pinnedPeer = peer, pinnedLabel = label, pinnedSource = source)
                } else {
                    st
                }
            }
        }
        applyKeepScreenOn(prefs.keepScreenOn)
        bindViews()
        applyWindowInsets()
        configureWebView()
        setupListeners()
        observeServiceState()

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (webView.visibility == View.VISIBLE && webView.canGoBack()) {
                        webView.goBack()
                    } else {
                        moveTaskToBack(true)
                    }
                }
            },
        )

        syncUiWithConfiguration(reloadWebView = true)
        if (savedInstanceState == null) {
            handleIncomingShareIntent(intent)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingShareIntent(intent)
    }

    override fun onResume() {
        super.onResume()
        VoxLoopStateBus.isAppInForeground = true
        applyKeepScreenOn(prefs.keepScreenOn)
        refreshPermissionUi()
        if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
            VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
        }
        notifyWebViewNativeSettingsChanged()
    }

    override fun onPause() {
        VoxLoopStateBus.isAppInForeground = false
        super.onPause()
    }

    override fun onStop() {
        releaseWebMicIfActive()
        super.onStop()
    }

    override fun onDestroy() {
        releaseWebMicIfActive()
        settingsDialog?.dismiss()
        settingsDialog = null
        settingsSheetView = null
        apiClient.shutdown()
        webView.destroy()
        super.onDestroy()
    }

    private fun bindViews() {
        rootContainer = findViewById(R.id.rootContainer)
        btnHandsFreeToggle = findViewById(R.id.btnHandsFreeToggle)
        viewConnDot = findViewById(R.id.viewConnDot)
        micLevelBar = findViewById(R.id.micLevelBar)
        tvListenStatus = findViewById(R.id.tvListenStatus)
        tvListenSubtitle = findViewById(R.id.tvListenSubtitle)
        btnQuickStopCancel = findViewById(R.id.btnQuickStopCancel)
        btnBubbleToggle = findViewById(R.id.btnBubbleToggle)
        ivBubbleToggle = findViewById(R.id.ivBubbleToggle)
        btnSettings = findViewById(R.id.btnSettings)
        viewSettingsBadge = findViewById(R.id.viewSettingsBadge)
        pinnedSessionBar = findViewById(R.id.pinnedSessionBar)
        tvPinnedSessionLabel = findViewById(R.id.tvPinnedSessionLabel)
        btnUnpinSession = findViewById(R.id.btnUnpinSession)
        webView = findViewById(R.id.webView)
        setupContainer = findViewById(R.id.setupContainer)
        etSetupServerUrl = findViewById(R.id.etSetupServerUrl)
        etSetupToken = findViewById(R.id.etSetupToken)
        tvSetupError = findViewById(R.id.tvSetupError)
        btnSetupConnect = findViewById(R.id.btnSetupConnect)
    }

    private fun applyWindowInsets() {
        ViewCompat.setOnApplyWindowInsetsListener(rootContainer) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun configureWebView() {
        webView.setBackgroundColor(ContextCompat.getColor(this, R.color.vi_ground))
        webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mediaPlaybackRequiresUserGesture = false
            setSupportMultipleWindows(true)
            javaScriptCanOpenWindowsAutomatically = true
            mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
            cacheMode = WebSettings.LOAD_DEFAULT
        }

        webView.addJavascriptInterface(VoxLoopAndroidBridge(), "VoxLoopAndroid")

        webView.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String?, favicon: android.graphics.Bitmap?) {
                super.onPageStarted(view, url, favicon)
                webViewPageLoaded = false
                lastDispatchedNativeState = null
                releaseWebMicIfActive()
                injectNativeBootstrap(view)
            }

            override fun onPageFinished(view: WebView, url: String?) {
                super.onPageFinished(view, url)
                webViewPageLoaded = true
                injectNativeBootstrap(view)
                maybeDispatchNativeStateToWebView(VoxLoopStateBus.state.value, force = true)
                val pendingJson = pendingSharedAttachmentJson
                if (pendingJson != null) {
                    pendingSharedAttachmentJson = null
                    dispatchSharedAttachmentToWebView(pendingJson)
                }
                VoxLoopStateBus.chatSwitchRequests.value?.let { pendingSwitch ->
                    dispatchChatSwitchToWebView(pendingSwitch)
                }
            }

            override fun shouldOverrideUrlLoading(
                view: WebView,
                request: WebResourceRequest,
            ): Boolean {
                val target = request.url?.toString().orEmpty()
                if (!UrlValidator.isSafeHttpUrl(target)) {
                    return true
                }
                if (isSameOriginAsServer(target)) {
                    return false
                }
                openExternalBrowser(target)
                return true
            }
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(request: PermissionRequest) {
                val wantsAudio = request.resources.contains(PermissionRequest.RESOURCE_AUDIO_CAPTURE)
                if (wantsAudio && hasMicPermission()) {
                    request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE))
                } else {
                    request.deny()
                }
            }

            override fun onCreateWindow(
                view: WebView,
                isDialog: Boolean,
                isUserGesture: Boolean,
                resultMsg: Message?,
            ): Boolean {
                val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
                val tempWebView = WebView(this@MainActivity)
                tempWebView.webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(
                        child: WebView,
                        request: WebResourceRequest,
                    ): Boolean {
                        val url = request.url?.toString().orEmpty()
                        if (UrlValidator.isSafeHttpUrl(url)) {
                            openExternalBrowser(url)
                        }
                        child.destroy()
                        return true
                    }
                }
                transport.webView = tempWebView
                resultMsg.sendToTarget()
                return true
            }
        }
    }

    private fun injectNativeBootstrap(view: WebView) {
        val quotedDeviceId = JSONObject.quote(prefs.deviceId)
        val quotedToken = JSONObject.quote(prefs.token)
        val nativeAudioHandlesAutoplay = prefs.autoPlayAudio && prefs.backgroundServiceEnabled
        val js = """
            (function() {
              try {
                window.__VOXLOOP_NATIVE_ANDROID__ = true;
                window.__VOXLOOP_ANDROID_DEVICE_ID__ = $quotedDeviceId;
                window.__VOXLOOP_NATIVE_AUDIO_ACTIVE__ = $nativeAudioHandlesAutoplay;
                if (window.localStorage) {
                  window.localStorage.setItem('voxloop.device_id', $quotedDeviceId);
                  if ($quotedToken) {
                    window.localStorage.setItem('voxloop.token', $quotedToken);
                  }
                }
                if (!window.__VOXLOOP_PLAY_GUARD_INSTALLED__ && window.HTMLMediaElement) {
                  window.__VOXLOOP_PLAY_GUARD_INSTALLED__ = true;
                  var origPlay = HTMLMediaElement.prototype.play;
                  HTMLMediaElement.prototype.play = function() {
                    var active = Boolean(window.__VOXLOOP_NATIVE_AUDIO_ACTIVE__);
                    var userGesture = Boolean(navigator.userActivation && navigator.userActivation.isActive);
                    if (active && !userGesture) {
                      return Promise.resolve();
                    }
                    return origPlay.apply(this, arguments);
                  };
                }
              } catch (e) {}
            })();
        """.trimIndent()
        view.evaluateJavascript(js, null)
    }

    private fun setupListeners() {
        btnHandsFreeToggle.setOnClickListener {
            if (!prefs.isConfigured()) {
                openSettingsSheet()
                return@setOnClickListener
            }

            val currentState = VoxLoopStateBus.state.value
            if (currentState.manualRecording) {
                VoxLoopForegroundService.stopManualRecordingAndSend(this)
                return@setOnClickListener
            }

            if (currentState.micForegroundBlocked && prefs.alwaysListening) {
                if (!hasMicPermission()) {
                    pendingEnableListeningAfterMicGrant = true
                    requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                    return@setOnClickListener
                }
                webMicActiveRequested.set(false)
                VoxLoopForegroundService.setListening(this, true)
                return@setOnClickListener
            }

            val currentlyListening = prefs.alwaysListening
            if (!currentlyListening) {
                if (!hasMicPermission()) {
                    pendingEnableListeningAfterMicGrant = true
                    requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                    return@setOnClickListener
                }
                requestNotificationsIfNeeded()
                webMicActiveRequested.set(false)
                prefs.alwaysListening = true
                prefs.backgroundServiceEnabled = true
                VoxLoopForegroundService.setListening(this, true)
                if (loadedServerUrl.isNotEmpty()) {
                    injectNativeBootstrap(webView)
                }
            } else {
                prefs.alwaysListening = false
                VoxLoopForegroundService.setListening(this, false)
            }
        }

        btnQuickStopCancel.setOnClickListener {
            val state = VoxLoopStateBus.state.value
            when {
                state.isPlayingTts -> {
                    VoxLoopForegroundService.stopTtsPlayback(this, clearQueue = true)
                }
                (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) || state.transcribing -> {
                    VoxLoopForegroundService.cancelHandsFreeUtterance(this)
                }
            }
        }

        btnBubbleToggle.setOnClickListener {
            if (!prefs.isConfigured()) {
                openSettingsSheet()
                return@setOnClickListener
            }

            if (!Settings.canDrawOverlays(this)) {
                prefs.floatingBubbleEnabled = true
                Toast.makeText(
                    this,
                    "Enable 'Display over other apps' for the floating PTT bubble.",
                    Toast.LENGTH_SHORT,
                ).show()
                requestOverlayPermission()
                return@setOnClickListener
            }

            val next = !prefs.floatingBubbleEnabled
            if (next) {
                if (!hasMicPermission()) {
                    pendingEnableBubbleAfterMicGrant = true
                    requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                    return@setOnClickListener
                }
                requestNotificationsIfNeeded()
                prefs.floatingBubbleEnabled = true
                prefs.backgroundServiceEnabled = true
                VoxLoopForegroundService.setFloatingBubble(this, true)
                injectNativeBootstrap(webView)
                notifyWebViewNativeSettingsChanged()
            } else {
                prefs.floatingBubbleEnabled = false
                VoxLoopForegroundService.setFloatingBubble(this, false)
                notifyWebViewNativeSettingsChanged()
            }
        }

        btnSettings.setOnClickListener {
            openSettingsSheet()
        }

        btnUnpinSession.setOnClickListener {
            VoxLoopForegroundService.clearPinnedTarget(this)
        }

        btnSetupConnect.setOnClickListener {
            val normalized = UrlValidator.normalizeServerUrl(etSetupServerUrl.text?.toString())
            if (normalized.isEmpty()) {
                tvSetupError.text = "Enter a valid http:// or https:// server URL."
                tvSetupError.visibility = View.VISIBLE
                return@setOnClickListener
            }
            tvSetupError.visibility = View.GONE
            prefs.serverUrl = normalized
            prefs.token = etSetupToken.text?.toString().orEmpty()
            prefs.backgroundServiceEnabled = true
            requestNotificationsIfNeeded()
            syncUiWithConfiguration(reloadWebView = true)
            VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_RECONFIGURE)
        }
    }

    private fun observeServiceState() {
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                launch {
                    VoxLoopStateBus.state.collect { state ->
                        renderTopControlBar(state)
                        maybeDispatchNativeStateToWebView(state)
                    }
                }
                launch {
                    VoxLoopStateBus.sharedAttachmentPreviewEvents.collect { rawJson ->
                        if (webViewPageLoaded && loadedServerUrl.isNotEmpty()) {
                            dispatchSharedAttachmentToWebView(rawJson)
                        } else {
                            pendingSharedAttachmentJson = rawJson
                        }
                    }
                }
                launch {
                    VoxLoopStateBus.chatSwitchRequests.collect { req ->
                        if (req != null && webViewPageLoaded && loadedServerUrl.isNotEmpty()) {
                            dispatchChatSwitchToWebView(req)
                        }
                    }
                }
            }
        }
    }

    private fun renderTopControlBar(state: VoxLoopServiceState) {
        val isRecording = state.manualRecording || (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING)
        val bgRes = when {
            isRecording -> R.drawable.bg_pill_speaking
            state.alwaysListening || state.isPlayingTts -> R.drawable.bg_pill_listening
            else -> R.drawable.bg_pill_idle
        }
        btnHandsFreeToggle.setBackgroundResource(bgRes)

        val bubbleBgRes = when {
            state.manualRecording -> R.drawable.bg_pill_speaking
            state.floatingBubbleVisible -> R.drawable.bg_pill_listening
            else -> R.drawable.bg_pill_idle
        }
        val bubbleTintRes = when {
            state.manualRecording -> R.color.vi_tx
            state.floatingBubbleVisible -> R.color.vi_signal
            else -> R.color.vi_muted
        }
        btnBubbleToggle.setBackgroundResource(bubbleBgRes)
        ivBubbleToggle.imageTintList = ColorStateList.valueOf(ContextCompat.getColor(this, bubbleTintRes))

        val dotColor = when {
            state.error != null && !state.connected -> R.color.vi_tx
            state.connected -> R.color.vi_ok
            state.serviceRunning -> R.color.vi_warn
            else -> R.color.vi_faint
        }
        viewConnDot.backgroundTintList = ColorStateList.valueOf(ContextCompat.getColor(this, dotColor))

        val meterColor = when {
            isRecording -> R.color.vi_tx
            state.isPlayingTts -> R.color.vi_amber
            state.alwaysListening -> R.color.vi_signal
            else -> R.color.vi_faint
        }
        val level = if (state.manualRecording ||
            (state.alwaysListening && !state.webMicActive && state.vadPhase != VadPhase.IDLE)
        ) {
            state.micLevel
        } else {
            0f
        }
        micLevelBar.update(level, meterColor)

        val baseStatus = state.compactBarLabel()
        val isLiveSpeechOrSend = state.manualRecording ||
            (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) ||
            state.transcribing
        val liveTargetLabel = state.liveTargetLabel?.takeIf { it.isNotBlank() }
        tvListenStatus.text = if (isLiveSpeechOrSend && liveTargetLabel != null) {
            "$baseStatus → $liveTargetLabel"
        } else {
            baseStatus
        }
        tvListenSubtitle.text = state.compactBarSubtitle(
            isConfigured = prefs.isConfigured(),
            silenceTimeoutMs = prefs.silenceTimeoutMs,
        )

        when {
            state.isPlayingTts -> {
                btnQuickStopCancel.setText(R.string.action_stop_short)
                val speaker = state.activePlayingAgentLabel()
                btnQuickStopCancel.contentDescription = if (speaker != null) {
                    "Stop $speaker speaking"
                } else {
                    getString(R.string.action_stop_speaking)
                }
                btnQuickStopCancel.visibility = View.VISIBLE
            }
            (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) || state.transcribing -> {
                btnQuickStopCancel.setText(R.string.action_cancel_short)
                btnQuickStopCancel.contentDescription = getString(R.string.action_cancel_utterance)
                btnQuickStopCancel.visibility = View.VISIBLE
            }
            else -> {
                btnQuickStopCancel.visibility = View.GONE
            }
        }

        val pinnedLabel = state.activePinnedDisplayLabel()
        if (pinnedLabel != null) {
            tvPinnedSessionLabel.text = getString(R.string.pinned_session_format, pinnedLabel)
            pinnedSessionBar.visibility = View.VISIBLE
        } else {
            pinnedSessionBar.visibility = View.GONE
        }
    }

    private fun syncUiWithConfiguration(reloadWebView: Boolean) {
        if (!prefs.isConfigured()) {
            setupContainer.visibility = View.VISIBLE
            webView.visibility = View.GONE
            loadedServerUrl = ""
            refreshPermissionUi()
            return
        }

        setupContainer.visibility = View.GONE
        webView.visibility = View.VISIBLE

        val targetUrl = prefs.serverUrl
        if (reloadWebView || loadedServerUrl != targetUrl) {
            loadedServerUrl = targetUrl
            webView.loadUrl(targetUrl)
        } else {
            injectNativeBootstrap(webView)
        }

        if (prefs.backgroundServiceEnabled) {
            VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
        }
        refreshPermissionUi()
    }

    private fun openSettingsSheet() {
        settingsDialog?.dismiss()
        val dialog = BottomSheetDialog(this, R.style.Theme_VoxLoop_BottomSheet)
        val view = LayoutInflater.from(this).inflate(R.layout.dialog_settings, null)
        dialog.setContentView(view)
        settingsDialog = dialog
        settingsSheetView = view

        val tvDeviceIdPill = view.findViewById<TextView>(R.id.tvDeviceIdPill)
        val etUrl = view.findViewById<EditText>(R.id.etSettingsServerUrl)
        val etToken = view.findViewById<EditText>(R.id.etSettingsToken)
        val tvError = view.findViewById<TextView>(R.id.tvSettingsError)
        val toggleSilence = view.findViewById<MaterialButtonToggleGroup>(R.id.toggleSilenceTimeout)
        val toggleSens = view.findViewById<MaterialButtonToggleGroup>(R.id.toggleVadSensitivity)
        val switchAutoPlay = view.findViewById<SwitchMaterial>(R.id.switchAutoPlay)
        val switchPauseDuringMedia = view.findViewById<SwitchMaterial>(R.id.switchPauseDuringMedia)
        val switchRemoteOpen = view.findViewById<SwitchMaterial>(R.id.switchRemoteOpen)
        val switchBgService = view.findViewById<SwitchMaterial>(R.id.switchBackgroundService)
        val switchFloatingBubble = view.findViewById<SwitchMaterial>(R.id.switchFloatingBubble)
        val switchBubbleReplyPopover = view.findViewById<SwitchMaterial>(R.id.switchBubbleReplyPopover)
        val btnSave = view.findViewById<MaterialButton>(R.id.btnSaveSettings)

        tvDeviceIdPill.text = prefs.deviceId
        tvDeviceIdPill.setOnClickListener {
            val cm = getSystemService(ClipboardManager::class.java)
            cm.setPrimaryClip(ClipData.newPlainText("VoxLoop Device ID", prefs.deviceId))
            Toast.makeText(this, "Copied device ID: ${prefs.deviceId}", Toast.LENGTH_SHORT).show()
        }

        etUrl.setText(prefs.serverUrl)
        etToken.setText(prefs.token)

        val initialSilenceMs = prefs.silenceTimeoutMs
        val silenceBtnId = when (initialSilenceMs) {
            1500L -> R.id.btnSilence1500
            2000L -> R.id.btnSilence2000
            4000L -> R.id.btnSilence4000
            5000L -> R.id.btnSilence5000
            else -> R.id.btnSilence3000
        }
        toggleSilence.check(silenceBtnId)

        val sensBtnId = when (prefs.vadSensitivity) {
            VadSensitivity.VERY_LOW -> R.id.btnSensVeryLow
            VadSensitivity.LOW -> R.id.btnSensLow
            VadSensitivity.HIGH -> R.id.btnSensHigh
            VadSensitivity.MEDIUM -> R.id.btnSensMed
        }
        toggleSens.check(sensBtnId)

        switchAutoPlay.isChecked = prefs.autoPlayAudio
        switchPauseDuringMedia.isChecked = prefs.pauseDuringMediaPlayback
        switchRemoteOpen.isChecked = prefs.allowRemoteOpen
        switchBgService.isChecked = prefs.backgroundServiceEnabled
        switchBubbleReplyPopover.isChecked = prefs.bubbleReplyPopoverEnabled
        suppressBubbleSwitchListener = true
        switchFloatingBubble.isChecked = prefs.floatingBubbleEnabled && Settings.canDrawOverlays(this)
        suppressBubbleSwitchListener = false

        switchPauseDuringMedia.setOnCheckedChangeListener { _, isChecked ->
            prefs.pauseDuringMediaPlayback = isChecked
            if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
            }
            notifyWebViewNativeSettingsChanged()
        }

        switchBubbleReplyPopover.setOnCheckedChangeListener { _, isChecked ->
            prefs.bubbleReplyPopoverEnabled = isChecked
            if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
            }
            notifyWebViewNativeSettingsChanged()
        }

        switchFloatingBubble.setOnCheckedChangeListener { _, isChecked ->
            if (suppressBubbleSwitchListener) return@setOnCheckedChangeListener
            if (isChecked) {
                prefs.floatingBubbleEnabled = true
                if (!Settings.canDrawOverlays(this)) {
                    suppressBubbleSwitchListener = true
                    switchFloatingBubble.isChecked = false
                    suppressBubbleSwitchListener = false
                    Toast.makeText(
                        this,
                        "Enable 'Display over other apps' to show the floating PTT bubble.",
                        Toast.LENGTH_SHORT,
                    ).show()
                    requestOverlayPermission()
                    notifyWebViewNativeSettingsChanged()
                    return@setOnCheckedChangeListener
                }
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.setFloatingBubble(this, true)
                }
            } else {
                prefs.floatingBubbleEnabled = false
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.setFloatingBubble(this, false)
                }
            }
            notifyWebViewNativeSettingsChanged()
        }

        // Permission cards
        view.findViewById<View>(R.id.cardPermMic).setOnClickListener {
            if (!hasMicPermission()) {
                requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
            } else {
                Toast.makeText(this, "Microphone permission already granted.", Toast.LENGTH_SHORT).show()
            }
        }
        view.findViewById<View>(R.id.cardPermNotif).setOnClickListener {
            if (!hasNotifPermission() && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                requestNotifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            } else {
                Toast.makeText(this, "Notifications already enabled.", Toast.LENGTH_SHORT).show()
            }
        }
        view.findViewById<View>(R.id.cardPermBattery).setOnClickListener {
            requestIgnoreBatteryOptimizations()
        }
        view.findViewById<View>(R.id.cardPermOverlay).setOnClickListener {
            requestOverlayPermission()
        }
        view.findViewById<View>(R.id.cardPermScreenCapture)?.setOnClickListener {
            requestScreenCapturePermission()
        }

        btnSave.setOnClickListener {
            val rawUrl = etUrl.text?.toString().orEmpty()
            val normalizedUrl = UrlValidator.normalizeServerUrl(rawUrl)
            if (rawUrl.isNotBlank() && normalizedUrl.isEmpty()) {
                tvError.text = "Server URL must be a valid http:// or https:// address."
                tvError.visibility = View.VISIBLE
                return@setOnClickListener
            }
            tvError.visibility = View.GONE

            val prevUrl = prefs.serverUrl
            val prevToken = prefs.token
            val prevAutoPlay = prefs.autoPlayAudio

            prefs.serverUrl = normalizedUrl
            prefs.token = etToken.text?.toString().orEmpty()
            prefs.silenceTimeoutMs = when (toggleSilence.checkedButtonId) {
                R.id.btnSilence1500 -> 1500L
                R.id.btnSilence2000 -> 2000L
                R.id.btnSilence4000 -> 4000L
                R.id.btnSilence5000 -> 5000L
                else -> if (initialSilenceMs == 2500L) 2500L else 3000L
            }
            prefs.vadSensitivity = when (toggleSens.checkedButtonId) {
                R.id.btnSensVeryLow -> VadSensitivity.VERY_LOW
                R.id.btnSensLow -> VadSensitivity.LOW
                R.id.btnSensHigh -> VadSensitivity.HIGH
                else -> VadSensitivity.MEDIUM
            }
            prefs.autoPlayAudio = switchAutoPlay.isChecked
            prefs.pauseDuringMediaPlayback = switchPauseDuringMedia.isChecked
            prefs.allowRemoteOpen = switchRemoteOpen.isChecked
            prefs.backgroundServiceEnabled = switchBgService.isChecked
            prefs.bubbleReplyPopoverEnabled = switchBubbleReplyPopover.isChecked
            if (Settings.canDrawOverlays(this)) {
                prefs.floatingBubbleEnabled = switchFloatingBubble.isChecked
            }

            dialog.dismiss()

            val serverChanged = prevUrl != prefs.serverUrl || prevToken != prefs.token
            val autoPlayTurnedOn = !prevAutoPlay && prefs.autoPlayAudio
            if (!prefs.backgroundServiceEnabled) {
                prefs.alwaysListening = false
                VoxLoopForegroundService.stop(this)
            } else if (prefs.isConfigured()) {
                val action = if (serverChanged) {
                    VoxLoopForegroundService.ACTION_RECONFIGURE
                } else {
                    VoxLoopForegroundService.ACTION_START
                }
                VoxLoopForegroundService.startOrUpdate(
                    this,
                    action,
                    claimActiveSpeaker = autoPlayTurnedOn,
                )
            }

            syncUiWithConfiguration(reloadWebView = serverChanged)
            notifyWebViewNativeSettingsChanged()
        }

        dialog.setOnDismissListener {
            if (settingsDialog === dialog) {
                settingsDialog = null
                settingsSheetView = null
            }
        }

        refreshPermissionUi()
        dialog.show()
    }

    private fun refreshPermissionUi() {
        val micOk = hasMicPermission()
        val notifOk = hasNotifPermission()
        val batteryOk = isIgnoringBatteryOptimizations()
        val overlayOk = Settings.canDrawOverlays(this)
        val screenCaptureOk = hasScreenCapturePermission()

        val needsAttention = !micOk || !notifOk || !batteryOk || !overlayOk
        viewSettingsBadge.visibility = if (needsAttention) View.VISIBLE else View.GONE
        viewSettingsBadge.backgroundTintList = ColorStateList.valueOf(
            ContextCompat.getColor(this, R.color.vi_warn),
        )

        val sheet = settingsSheetView ?: return
        stylePermissionBadge(sheet.findViewById(R.id.tvPermMicStatus), micOk)
        stylePermissionBadge(sheet.findViewById(R.id.tvPermNotifStatus), notifOk)
        stylePermissionBadge(sheet.findViewById(R.id.tvPermBatteryStatus), batteryOk)
        stylePermissionBadge(sheet.findViewById(R.id.tvPermOverlayStatus), overlayOk)
        styleOptionalPermissionBadge(sheet.findViewById(R.id.tvPermScreenCaptureStatus), screenCaptureOk)

        val switchBubble = sheet.findViewById<SwitchMaterial>(R.id.switchFloatingBubble)
        if (switchBubble != null) {
            val desired = prefs.floatingBubbleEnabled && overlayOk
            if (switchBubble.isChecked != desired) {
                suppressBubbleSwitchListener = true
                switchBubble.isChecked = desired
                suppressBubbleSwitchListener = false
            }
        }
    }

    private fun stylePermissionBadge(badge: TextView?, granted: Boolean) {
        if (badge == null) return
        if (granted) {
            badge.setText(R.string.perm_granted)
            badge.setTextColor(ContextCompat.getColor(this, R.color.vi_ok))
            badge.setBackgroundResource(R.drawable.bg_badge_ok)
        } else {
            badge.setText(R.string.perm_needed)
            badge.setTextColor(ContextCompat.getColor(this, R.color.vi_warn))
            badge.setBackgroundResource(R.drawable.bg_badge_warn)
        }
    }

    private fun styleOptionalPermissionBadge(badge: TextView?, granted: Boolean) {
        if (badge == null) return
        if (granted) {
            badge.setText(R.string.perm_granted)
            badge.setTextColor(ContextCompat.getColor(this, R.color.vi_ok))
            badge.setBackgroundResource(R.drawable.bg_badge_ok)
        } else {
            badge.setText(R.string.perm_optional)
            badge.setTextColor(ContextCompat.getColor(this, R.color.vi_warn))
            badge.setBackgroundResource(R.drawable.bg_badge_warn)
        }
    }

    private fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun hasNotifPermission(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return true
        return ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun hasScreenCapturePermission(): Boolean {
        return RecentScreenshotFinder.hasScreenshotFolderPermission(this, prefs)
    }

    private fun isIgnoringBatteryOptimizations(): Boolean {
        val pm = getSystemService(PowerManager::class.java) ?: return false
        return runCatching { pm.isIgnoringBatteryOptimizations(packageName) }.getOrDefault(false)
    }

    private fun requestNotificationsIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && !hasNotifPermission()) {
            requestNotifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    @SuppressLint("BatteryLife")
    private fun requestIgnoreBatteryOptimizations() {
        if (isIgnoringBatteryOptimizations()) {
            Toast.makeText(this, "Battery optimization already disabled for VoxLoop.", Toast.LENGTH_SHORT).show()
            return
        }
        val intent = Intent(
            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            Uri.parse("package:$packageName"),
        )
        runCatching { startActivity(intent) }.onFailure {
            runCatching { startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
        }
    }

    private fun requestOverlayPermission() {
        if (Settings.canDrawOverlays(this)) {
            if (OemPermissionHelper.isXiaomiFamily(Build.MANUFACTURER, Build.BRAND)) {
                Toast.makeText(
                    this,
                    OemPermissionHelper.XIAOMI_BG_POPUP_HINT,
                    Toast.LENGTH_LONG,
                ).show()
                val oemIntent = OemPermissionHelper.buildXiaomiAppPermEditorIntent(packageName)
                runCatching { startActivity(oemIntent) }.onFailure {
                    runCatching {
                        startActivity(OemPermissionHelper.buildAppDetailsFallbackIntent(packageName))
                    }
                }
            } else {
                Toast.makeText(this, "Display over other apps already granted.", Toast.LENGTH_SHORT).show()
            }
            return
        }
        val intent = Intent(
            Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
            Uri.parse("package:$packageName"),
        )
        runCatching { startActivity(intent) }
    }

    private fun requestScreenCapturePermission() {
        val intent = RecentScreenshotFinder.buildOpenScreenshotFolderIntent()
        runCatching {
            openScreenshotFolderLauncher.launch(intent)
        }.onFailure { err ->
            Log.w("MainActivity", "Failed to open Screenshots folder picker", err)
            Toast.makeText(
                this,
                "No folder picker is available on this device.",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private fun handleIncomingShareIntent(shareIntent: Intent?) {
        if (shareIntent?.action != Intent.ACTION_SEND) return

        val extraStreamUri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            shareIntent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            shareIntent.getParcelableExtra(Intent.EXTRA_STREAM)
        }
        val clipDataItem = shareIntent.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        val clipDataUri: Uri? = clipDataItem?.uri

        val sharedText = shareIntent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
            ?: clipDataItem?.text?.toString()
        val sharedSubject = shareIntent.getCharSequenceExtra(Intent.EXTRA_SUBJECT)?.toString()
            ?.takeIf { it.isNotBlank() }
            ?: shareIntent.getCharSequenceExtra(Intent.EXTRA_TITLE)?.toString()

        val shareKind = SharedContentResolver.classifyIncomingShare(
            intentType = shareIntent.type,
            hasExtraStream = extraStreamUri != null,
            hasClipDataUri = clipDataUri != null,
            sharedText = sharedText,
        )
        if (shareKind == IncomingShareKind.NONE) return

        if (!prefs.isConfigured()) {
            Toast.makeText(this, "Configure VoxLoop Server URL before sharing.", Toast.LENGTH_SHORT).show()
            return
        }

        when (shareKind) {
            IncomingShareKind.TEXT_ONLY -> {
                if (hasMicPermission()) {
                    requestNotificationsIfNeeded()
                    prefs.backgroundServiceEnabled = true
                    VoxLoopForegroundService.startSharedTextRecording(
                        context = this,
                        sharedText = sharedText,
                        sharedSubject = sharedSubject,
                    )
                    return
                }
                Toast.makeText(
                    this,
                    "Grant Microphone permission in VoxLoop to record with shared link/text.",
                    Toast.LENGTH_LONG,
                ).show()
            }
            IncomingShareKind.FILE_ONLY,
            IncomingShareKind.FILE_AND_TEXT,
            -> {
                val fileUri = extraStreamUri ?: clipDataUri ?: return
                val includeText = shareKind == IncomingShareKind.FILE_AND_TEXT
                if (hasMicPermission()) {
                    requestNotificationsIfNeeded()
                    prefs.backgroundServiceEnabled = true
                    VoxLoopForegroundService.startSharedFileRecording(
                        context = this,
                        fileUri = fileUri,
                        intentMime = shareIntent.type,
                        sharedText = if (includeText) sharedText else null,
                        sharedSubject = if (includeText) sharedSubject else null,
                    )
                    return
                }

                val serverUrl = prefs.serverUrl
                val token = prefs.token
                val intentMime = shareIntent.type

                lifecycleScope.launch {
                    val uploadResult = withContext(Dispatchers.IO) {
                        runCatching {
                            val payload = SharedContentResolver.readSharedFilePayload(
                                context = applicationContext,
                                uri = fileUri,
                                intentMime = intentMime,
                            ).getOrThrow()
                            val uploaded = apiClient.uploadAttachment(
                                serverUrl = serverUrl,
                                token = token,
                                fileBytes = payload.bytes,
                                filename = payload.filename,
                                mime = payload.mime,
                            )
                            payload.filename to uploaded
                        }.onFailure { err ->
                            Log.w("MainActivity", "Failed to upload shared file", err)
                        }
                    }

                    if (isFinishing || isDestroyed) return@launch
                    val (filename, uploaded) = uploadResult.getOrElse { err ->
                        val reason = ImageAttachmentEncoder.shortErrorReason(err)
                        Toast.makeText(
                            this@MainActivity,
                            "Failed to share file: $reason",
                            Toast.LENGTH_LONG,
                        ).show()
                        return@launch
                    }

                    VoxLoopStateBus.stageSharedAttachment(uploaded.id)
                    if (webViewPageLoaded && loadedServerUrl.isNotEmpty()) {
                        dispatchSharedAttachmentToWebView(uploaded.rawJson)
                    } else {
                        pendingSharedAttachmentJson = uploaded.rawJson
                    }
                    Toast.makeText(
                        this@MainActivity,
                        "$filename attached — grant Mic permission to auto-record.",
                        Toast.LENGTH_LONG,
                    ).show()
                }
            }
            IncomingShareKind.NONE -> Unit
        }
    }

    private fun dispatchSharedAttachmentToWebView(rawJson: String) {
        if (isFinishing || isDestroyed || !::webView.isInitialized || loadedServerUrl.isEmpty()) {
            return
        }
        val quotedJson = JSONObject.quote(rawJson)
        val js = """
            (function() {
              try {
                var detail = JSON.parse($quotedJson);
                window.dispatchEvent(new CustomEvent('voxloop:shared-attachment', { detail: detail }));
              } catch (e) {}
            })();
        """.trimIndent()
        webView.evaluateJavascript(js, null)
    }

    private fun dispatchChatSwitchToWebView(req: ChatSwitchRequest) {
        if (isFinishing || isDestroyed || !::webView.isInitialized || loadedServerUrl.isEmpty()) {
            return
        }
        if (req.seq <= lastDispatchedChatSwitchSeq) {
            VoxLoopStateBus.consumeChatSwitch(req.seq)
            return
        }
        lastDispatchedChatSwitchSeq = req.seq
        VoxLoopStateBus.consumeChatSwitch(req.seq)
        val js = "window.__voxloopSwitchChat?.(${JSONObject.quote(req.peer)}, ${JSONObject.quote(req.label)});"
        webView.evaluateJavascript(js, null)
    }

    private fun isSameOriginAsServer(url: String): Boolean {
        val server = prefs.serverUrl
        if (server.isBlank()) return false
        return try {
            val serverUri = Uri.parse(server)
            val targetUri = Uri.parse(url)
            serverUri.scheme.equals(targetUri.scheme, ignoreCase = true) &&
                serverUri.host.equals(targetUri.host, ignoreCase = true) &&
                serverUri.port == targetUri.port
        } catch (_: Exception) {
            false
        }
    }

    private fun openExternalBrowser(url: String) {
        if (!UrlValidator.isSafeHttpUrl(url)) return
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { startActivity(intent) }
    }

    private fun currentPermissionsState(): NativePermissionsState {
        return NativePermissionsState(
            mic = hasMicPermission(),
            notifications = hasNotifPermission(),
            battery = isIgnoringBatteryOptimizations(),
            overlay = Settings.canDrawOverlays(this),
            screenCapture = hasScreenCapturePermission(),
        )
    }

    private fun notifyWebViewNativeSettingsChanged() {
        if (isFinishing || isDestroyed || !::webView.isInitialized || loadedServerUrl.isEmpty()) {
            return
        }
        val eventName = JSONObject.quote(NativeSettingsBridgeLogic.EVENT_NATIVE_SETTINGS_CHANGED)
        val js = "window.dispatchEvent(new Event($eventName));"
        webView.evaluateJavascript(js, null)
    }

    private fun maybeDispatchNativeStateToWebView(
        state: VoxLoopServiceState,
        force: Boolean = false,
    ) {
        if (isFinishing || isDestroyed || !::webView.isInitialized || !webViewPageLoaded || loadedServerUrl.isEmpty()) {
            return
        }
        val snapshot = state.toNativeBridgeSnapshot()
        if (!force && snapshot == lastDispatchedNativeState) {
            return
        }
        lastDispatchedNativeState = snapshot
        val quotedJson = JSONObject.quote(snapshot.toJsonString())
        val js = """
            (function() {
              try {
                window.dispatchEvent(new CustomEvent('voxloop:native-state-changed', { detail: JSON.parse($quotedJson) }));
              } catch (e) {}
            })();
        """.trimIndent()
        webView.evaluateJavascript(js, null)
    }

    private fun handleNativeSettingSideEffects(result: NativeSettingUpdateResult.Applied) {
        if (isFinishing || isDestroyed) return
        when (result.key) {
            NativeSettingKey.AUTO_PLAY_AUDIO -> {
                if (::webView.isInitialized && loadedServerUrl.isNotEmpty()) {
                    injectNativeBootstrap(webView)
                }
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(
                        this,
                        VoxLoopForegroundService.ACTION_START,
                        claimActiveSpeaker = result.boolValue == true,
                    )
                }
            }
            NativeSettingKey.PAUSE_DURING_MEDIA_PLAYBACK -> {
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
            }
            NativeSettingKey.FLOATING_BUBBLE_ENABLED -> {
                val enabled = result.boolValue ?: return
                if (enabled) {
                    if (!Settings.canDrawOverlays(this)) {
                        Toast.makeText(
                            this,
                            "Enable 'Display over other apps' to show the floating PTT bubble.",
                            Toast.LENGTH_SHORT,
                        ).show()
                        requestOverlayPermission()
                    } else if (!hasMicPermission()) {
                        pendingEnableBubbleAfterMicGrant = true
                        requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                    } else {
                        requestNotificationsIfNeeded()
                        if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                            VoxLoopForegroundService.setFloatingBubble(this, true)
                        }
                    }
                } else {
                    if (prefs.isConfigured() &&
                        (prefs.backgroundServiceEnabled || VoxLoopStateBus.state.value.serviceRunning)
                    ) {
                        VoxLoopForegroundService.setFloatingBubble(this, false)
                    }
                }
                refreshPermissionUi()
            }
            NativeSettingKey.FLOATING_BUBBLE_OPACITY -> {
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
            }
            NativeSettingKey.BUBBLE_REPLY_POPOVER_ENABLED -> {
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
            }
            NativeSettingKey.LIVE_TARGET_PREVIEW_ENABLED -> {
                val enabled = result.boolValue ?: prefs.liveTargetPreviewEnabled
                VoxLoopForegroundService.onLiveTargetPreviewSettingChanged(this, enabled)
            }
            NativeSettingKey.ALLOW_REMOTE_OPEN -> {
                // Read dynamically by VoxLoopForegroundService on incoming open_url events.
            }
            NativeSettingKey.BACKGROUND_SERVICE_ENABLED -> {
                val enabled = result.boolValue ?: return
                if (!enabled) {
                    VoxLoopForegroundService.stop(this)
                } else if (prefs.isConfigured()) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
                if (::webView.isInitialized && loadedServerUrl.isNotEmpty()) {
                    injectNativeBootstrap(webView)
                }
            }
            NativeSettingKey.SILENCE_TIMEOUT_MS -> {
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
                renderTopControlBar(VoxLoopStateBus.state.value)
            }
            NativeSettingKey.VAD_SENSITIVITY -> {
                if (prefs.isConfigured() && prefs.backgroundServiceEnabled) {
                    VoxLoopForegroundService.startOrUpdate(this, VoxLoopForegroundService.ACTION_START)
                }
            }
        }
        notifyWebViewNativeSettingsChanged()
    }

    private fun handleRequestNativePermission(kind: NativePermissionKind) {
        if (isFinishing || isDestroyed) return
        when (kind) {
            NativePermissionKind.MIC -> {
                if (!hasMicPermission()) {
                    requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                } else {
                    notifyWebViewNativeSettingsChanged()
                }
            }
            NativePermissionKind.NOTIFICATIONS -> {
                if (!hasNotifPermission() && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    requestNotifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                } else {
                    notifyWebViewNativeSettingsChanged()
                }
            }
            NativePermissionKind.BATTERY -> {
                requestIgnoreBatteryOptimizations()
            }
            NativePermissionKind.OVERLAY -> {
                requestOverlayPermission()
            }
            NativePermissionKind.SCREEN_CAPTURE -> {
                requestScreenCapturePermission()
            }
        }
    }

    private fun applyKeepScreenOn(enabled: Boolean) {
        runOnUiThread {
            if (isFinishing || isDestroyed) return@runOnUiThread
            if (enabled) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
        }
    }

    private fun releaseWebMicIfActive() {
        val hadLocal = webMicActiveRequested.compareAndSet(true, false)
        if (hadLocal || VoxLoopStateBus.state.value.webMicActive) {
            VoxLoopForegroundService.setWebMicActive(this, false)
        }
    }

    inner class VoxLoopAndroidBridge {
        @JavascriptInterface
        fun getDeviceId(): String = prefs.deviceId

        @JavascriptInterface
        fun getToken(): String = prefs.token

        @JavascriptInterface
        fun isAlwaysListening(): Boolean = VoxLoopStateBus.state.value.alwaysListening

        @JavascriptInterface
        fun stopSpeaking(): Boolean {
            return VoxLoopForegroundService.stopTtsPlayback(this@MainActivity, clearQueue = true)
        }

        @JavascriptInterface
        fun cancelHandsFreeUtterance(): Boolean {
            return VoxLoopForegroundService.cancelHandsFreeUtterance(this@MainActivity)
        }

        @JavascriptInterface
        fun isLiveTargetPreviewEnabled(): Boolean {
            return VoxLoopPrefs.isLiveTargetPreviewEnabled(this@MainActivity)
        }

        @JavascriptInterface
        fun setLiveTargetPreviewEnabled(enabled: Boolean) {
            VoxLoopPrefs.setLiveTargetPreviewEnabled(this@MainActivity, enabled)
            runOnUiThread {
                VoxLoopForegroundService.onLiveTargetPreviewSettingChanged(this@MainActivity, enabled)
                notifyWebViewNativeSettingsChanged()
            }
        }

        @JavascriptInterface
        fun selectLiveTargetOverride(peer: String): Boolean {
            return VoxLoopForegroundService.selectLiveTargetOverride(this@MainActivity, peer)
        }

        @JavascriptInterface
        fun setPinnedTarget(peer: String?, label: String?, source: String?): Boolean {
            val trimmedPeer = peer?.trim().orEmpty()
            if (trimmedPeer.isEmpty()) return false
            val resolvedLabel = label?.trim()
                ?.takeIf { it.isNotEmpty() && !it.equals("null", ignoreCase = true) && !it.equals("undefined", ignoreCase = true) }
                ?: trimmedPeer
            val resolvedSource = source?.trim()
                ?.takeIf { it.isNotEmpty() && !it.equals("null", ignoreCase = true) && !it.equals("undefined", ignoreCase = true) }
            return VoxLoopForegroundService.setPinnedTarget(
                context = this@MainActivity,
                peer = trimmedPeer,
                label = resolvedLabel,
                source = resolvedSource,
            )
        }

        @JavascriptInterface
        fun clearPinnedTarget(): Boolean {
            return VoxLoopForegroundService.clearPinnedTarget(this@MainActivity)
        }

        @JavascriptInterface
        fun getNativeState(): String {
            return VoxLoopStateBus.state.value.toNativeBridgeSnapshot().toJsonString()
        }

        @JavascriptInterface
        fun setWebMicActive(active: Boolean) {
            if (active) {
                webMicActiveRequested.set(true)
                VoxLoopForegroundService.setWebMicActiveImmediateIfRunning(true)
            } else {
                webMicActiveRequested.set(false)
            }
            runOnUiThread {
                val canHoldMic = !isFinishing &&
                    !isDestroyed &&
                    lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
                if (active && canHoldMic) {
                    if (!VoxLoopStateBus.state.value.webMicActive) {
                        VoxLoopForegroundService.setWebMicActive(this@MainActivity, true)
                    }
                } else {
                    webMicActiveRequested.set(false)
                    VoxLoopForegroundService.setWebMicActive(this@MainActivity, false)
                }
            }
        }

        @JavascriptInterface
        fun openExternalUrl(url: String) {
            if (UrlValidator.isSafeHttpUrl(url)) {
                runOnUiThread { openExternalBrowser(url) }
            }
        }

        @JavascriptInterface
        fun getNativeSettings(): String {
            return NativeSettingsBridgeLogic.serialize(prefs, currentPermissionsState())
        }

        @JavascriptInterface
        fun updateNativeSetting(key: String, value: String): Boolean {
            val result = NativeSettingsBridgeLogic.applyUpdate(prefs, key, value)
            if (result !is NativeSettingUpdateResult.Applied) {
                return false
            }
            runOnUiThread { handleNativeSettingSideEffects(result) }
            return true
        }

        @JavascriptInterface
        fun requestNativePermission(kind: String) {
            val parsed = NativePermissionKind.fromWireKind(kind) ?: return
            runOnUiThread { handleRequestNativePermission(parsed) }
        }

        @JavascriptInterface
        fun openNativeSettings() {
            runOnUiThread { openSettingsSheet() }
        }

        @JavascriptInterface
        fun getKeepScreenOn(): Boolean = prefs.keepScreenOn

        @JavascriptInterface
        fun setKeepScreenOn(enabled: Boolean) {
            prefs.keepScreenOn = enabled
            applyKeepScreenOn(enabled)
        }

        @JavascriptInterface
        fun getPlaybackRate(): Float = prefs.playbackRate

        @JavascriptInterface
        fun setPlaybackRate(rate: Float) {
            val sanitized = VoxLoopPrefs.sanitizePlaybackRate(rate)
            prefs.playbackRate = sanitized
            VoxLoopStateBus.setPlaybackRate(sanitized)
        }

        @JavascriptInterface
        fun getBargeInMode(): String = prefs.bargeInMode

        @JavascriptInterface
        fun setBargeInMode(mode: String) {
            val normalized = VoxLoopPrefs.normalizeBargeInMode(mode)
            prefs.bargeInMode = normalized
            runOnUiThread {
                VoxLoopForegroundService.onBargeInModeChanged(this@MainActivity, normalized)
                notifyWebViewNativeSettingsChanged()
            }
        }
    }
}
