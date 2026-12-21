package dev.voxloop.tv

import android.annotation.SuppressLint
import android.content.Intent
import android.graphics.ColorMatrix
import android.graphics.ColorMatrixColorFilter
import android.graphics.Paint
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.LayoutInflater
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

class TvMainActivity : AppCompatActivity() {

    private enum class Screen { PAIRING, STANDBY, BROWSER }

    private lateinit var prefs: TvPrefs

    private lateinit var layoutPairing: View
    private lateinit var layoutStandby: View
    private lateinit var layoutBrowser: FrameLayout

    // Pairing views
    private lateinit var tvPairingDeviceId: TextView
    private lateinit var imgPairingQr: ImageView
    private lateinit var tvPairingUrl: TextView
    private lateinit var tvPairingPin: TextView
    private lateinit var tvPairingTailscale: TextView
    private lateinit var etDeviceName: EditText
    private lateinit var etServerUrl: EditText
    private lateinit var etToken: EditText
    private lateinit var tvPairingError: TextView
    private lateinit var btnManualConnect: Button
    private lateinit var btnManualCancel: Button

    // Standby views
    private lateinit var tvStatusPill: TextView
    private lateinit var tvStandbyMeta: TextView
    private lateinit var btnStandbySettings: Button
    private lateinit var tvRecentEmpty: TextView
    private lateinit var recentListContainer: LinearLayout

    // Browser views
    private lateinit var webView: WebView
    private lateinit var pointerOverlay: TvPointerOverlayView
    private lateinit var webProgressBar: ProgressBar
    private lateinit var tvHudToast: TextView
    private lateinit var controlOverlay: View
    private lateinit var tvOverlayUrl: TextView
    private lateinit var tvOverlayStatus: TextView
    private lateinit var btnCtrlBack: Button
    private lateinit var btnCtrlForward: Button
    private lateinit var btnCtrlReload: Button
    private lateinit var btnCtrlZoomOut: Button
    private lateinit var btnCtrlZoomIn: Button
    private lateinit var btnCtrlMode: Button
    private lateinit var btnCtrlDisplay: Button
    private lateinit var btnCtrlHome: Button
    private lateinit var btnCtrlSettings: Button
    private lateinit var btnCtrlHide: Button

    private val mainHandler = Handler(Looper.getMainLooper())
    private var pairingServer: TvPairingServer? = null
    private var eventsJob: Job? = null
    private var defaultUserAgent: String = ""
    private var currentScreen: Screen = Screen.PAIRING
    private var previousScreenBeforePairing: Screen = Screen.STANDBY
    private var currentUrl: String = ""
    private var lastConnectionState: ConnectionState = ConnectionState.IDLE
    private var lastConnectionDetail: String = "Standby"
    private var intentPendingOpenUrl: Pair<String, String>? = null
    private var intentPendingHome: Boolean = false

    private val hideHudRunnable = Runnable {
        tvHudToast.visibility = View.GONE
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContentView(R.layout.activity_tv_main)

        prefs = TvPrefs(this)
        bindViews()
        setupWebView()
        setupClickListeners()
        observeConnectionStatus()

        val configChanged = applyIntentExtras(intent)
        if (prefs.isConfigured) {
            if (configChanged) {
                TvBackgroundService.reconfigure(this)
            } else {
                TvBackgroundService.start(this)
            }
            if (intentPendingOpenUrl == null) {
                showStandbyScreen()
            }
        } else {
            showPairingScreen(canCancel = false)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val configChanged = applyIntentExtras(intent)
        if (prefs.isConfigured) {
            stopPairingServer()
            if (configChanged) {
                TvBackgroundService.reconfigure(this)
            } else {
                TvBackgroundService.start(this)
            }
            if (currentScreen == Screen.PAIRING && intentPendingOpenUrl == null && !intentPendingHome) {
                showStandbyScreen()
            } else {
                refreshStandbyMetadata()
            }
        }
    }

    override fun onStart() {
        super.onStart()
        if (currentScreen == Screen.PAIRING && pairingServer == null) {
            startPairingServer()
        }
    }

    override fun onResume() {
        super.onResume()
        if (prefs.isConfigured) {
            TvBackgroundService.start(this)
        }
        eventsJob?.cancel()
        eventsJob = lifecycleScope.launch {
            TvRuntimeBus.events.collect { event ->
                handleRemoteEvent(event)
            }
        }
        TvRuntimeBus.setActivityForeground(true)
        drainPendingWakeEvents()
    }

    override fun onPause() {
        TvRuntimeBus.setActivityForeground(false)
        eventsJob?.cancel()
        eventsJob = null
        super.onPause()
    }

    override fun onStop() {
        super.onStop()
        if (currentScreen == Screen.PAIRING) {
            stopPairingServer()
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        mainHandler.removeCallbacksAndMessages(null)
        stopPairingServer()
        runCatching { webView.destroy() }
    }

    private fun observeConnectionStatus() {
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                TvRuntimeBus.connectionStatus.collect { status ->
                    lastConnectionState = status.state
                    lastConnectionDetail = status.detail
                    updateConnectionUi()
                }
            }
        }
    }

    private fun drainPendingWakeEvents() {
        val busOpenUrl = TvRuntimeBus.consumePendingOpenUrl()
        val busHome = TvRuntimeBus.consumePendingHome()
        val fallbackOpen = intentPendingOpenUrl
        val fallbackHome = intentPendingHome
        intentPendingOpenUrl = null
        intentPendingHome = false

        when {
            busOpenUrl != null -> {
                openUrlInBrowser(busOpenUrl.url, busOpenUrl.label)
            }

            busHome -> {
                if (prefs.isConfigured) {
                    showStandbyScreen()
                }
            }

            fallbackOpen != null -> {
                openUrlInBrowser(fallbackOpen.first, fallbackOpen.second)
            }

            fallbackHome -> {
                if (prefs.isConfigured) {
                    showStandbyScreen()
                }
            }
        }
    }

    private fun bindViews() {
        layoutPairing = findViewById(R.id.layoutPairing)
        layoutStandby = findViewById(R.id.layoutStandby)
        layoutBrowser = findViewById(R.id.layoutBrowser)

        tvPairingDeviceId = findViewById(R.id.tvPairingDeviceId)
        imgPairingQr = findViewById(R.id.imgPairingQr)
        tvPairingUrl = findViewById(R.id.tvPairingUrl)
        tvPairingPin = findViewById(R.id.tvPairingPin)
        tvPairingTailscale = findViewById(R.id.tvPairingTailscale)
        etDeviceName = findViewById(R.id.etDeviceName)
        etServerUrl = findViewById(R.id.etServerUrl)
        etToken = findViewById(R.id.etToken)
        tvPairingError = findViewById(R.id.tvPairingError)
        btnManualConnect = findViewById(R.id.btnManualConnect)
        btnManualCancel = findViewById(R.id.btnManualCancel)

        tvStatusPill = findViewById(R.id.tvStatusPill)
        tvStandbyMeta = findViewById(R.id.tvStandbyMeta)
        btnStandbySettings = findViewById(R.id.btnStandbySettings)
        tvRecentEmpty = findViewById(R.id.tvRecentEmpty)
        recentListContainer = findViewById(R.id.recentListContainer)

        webView = findViewById(R.id.webView)
        pointerOverlay = findViewById(R.id.pointerOverlay)
        webProgressBar = findViewById(R.id.webProgressBar)
        tvHudToast = findViewById(R.id.tvHudToast)
        controlOverlay = findViewById(R.id.controlOverlay)
        tvOverlayUrl = findViewById(R.id.tvOverlayUrl)
        tvOverlayStatus = findViewById(R.id.tvOverlayStatus)
        btnCtrlBack = findViewById(R.id.btnCtrlBack)
        btnCtrlForward = findViewById(R.id.btnCtrlForward)
        btnCtrlReload = findViewById(R.id.btnCtrlReload)
        btnCtrlZoomOut = findViewById(R.id.btnCtrlZoomOut)
        btnCtrlZoomIn = findViewById(R.id.btnCtrlZoomIn)
        btnCtrlMode = findViewById(R.id.btnCtrlMode)
        btnCtrlDisplay = findViewById(R.id.btnCtrlDisplay)
        btnCtrlHome = findViewById(R.id.btnCtrlHome)
        btnCtrlSettings = findViewById(R.id.btnCtrlSettings)
        btnCtrlHide = findViewById(R.id.btnCtrlHide)
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun setupWebView() {
        webView.setBackgroundColor(ContextCompat.getColor(this, R.color.tv_ground))
        applyPictureSettings(prefs.pictureSettings)

        val settings = webView.settings
        defaultUserAgent = settings.userAgentString
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.useWideViewPort = true
        settings.loadWithOverviewMode = true
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
        settings.mediaPlaybackRequiresUserGesture = false
        settings.builtInZoomControls = false
        settings.displayZoomControls = false
        applyDesktopModeSetting()

        webView.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                val url = request?.url?.toString().orEmpty()
                return !TvWebActions.isAllowedUrl(url)
            }

            @Deprecated("Deprecated in Java")
            override fun shouldOverrideUrlLoading(view: WebView?, url: String?): Boolean {
                return !TvWebActions.isAllowedUrl(url.orEmpty())
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                super.onPageFinished(view, url)
                if (!url.isNullOrBlank()) {
                    currentUrl = url
                }
                applyZoomToPage(prefs.zoomPercent)
                updateOverlayMeta()
            }
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView?, newProgress: Int) {
                super.onProgressChanged(view, newProgress)
                if (newProgress in 1..99) {
                    webProgressBar.visibility = View.VISIBLE
                    webProgressBar.progress = newProgress
                } else {
                    webProgressBar.visibility = View.GONE
                }
            }
        }
    }

    private fun setupClickListeners() {
        btnManualConnect.setOnClickListener {
            val normalizedUrl = TvPrefs.normalizeServerUrl(etServerUrl.text.toString())
            if (!TvWebActions.isAllowedUrl(normalizedUrl)) {
                tvPairingError.text = "Enter a valid http:// or https:// server URL."
                tvPairingError.visibility = View.VISIBLE
                return@setOnClickListener
            }
            tvPairingError.visibility = View.GONE
            applyPairingConfig(
                PairingPayload(
                    serverUrl = normalizedUrl,
                    token = etToken.text.toString().trim(),
                    deviceName = etDeviceName.text.toString().trim(),
                )
            )
        }

        btnManualCancel.setOnClickListener {
            cancelPairing()
        }

        btnStandbySettings.setOnClickListener {
            previousScreenBeforePairing = Screen.STANDBY
            showPairingScreen(canCancel = true)
        }

        btnCtrlBack.setOnClickListener {
            if (webView.canGoBack()) {
                webView.goBack()
                showHudToast("Back")
            } else {
                showHudToast("At first page")
            }
        }
        btnCtrlForward.setOnClickListener {
            if (webView.canGoForward()) {
                webView.goForward()
                showHudToast("Forward")
            }
        }
        btnCtrlReload.setOnClickListener {
            webView.reload()
            showHudToast("Reloading")
            setControlOverlayVisible(false)
        }
        btnCtrlZoomOut.setOnClickListener {
            updateZoom(TvWebActions.nextZoom(prefs.zoomPercent, "zoom_out"))
        }
        btnCtrlZoomIn.setOnClickListener {
            updateZoom(TvWebActions.nextZoom(prefs.zoomPercent, "zoom_in"))
        }
        btnCtrlMode.setOnClickListener {
            toggleDesktopMode()
        }
        btnCtrlDisplay.setOnClickListener {
            setDisplayMode(prefs.displayMode.next())
        }
        btnCtrlHome.setOnClickListener {
            setControlOverlayVisible(false)
            showStandbyScreen()
        }
        btnCtrlSettings.setOnClickListener {
            setControlOverlayVisible(false)
            previousScreenBeforePairing = Screen.BROWSER
            showPairingScreen(canCancel = true)
        }
        btnCtrlHide.setOnClickListener {
            setControlOverlayVisible(false)
        }
    }

    private fun applyIntentExtras(intent: Intent?): Boolean {
        if (intent == null) return false
        var configChanged = false
        val extraServer = intent.getStringExtra(EXTRA_SERVER_URL)?.trim().orEmpty()
        val extraToken = intent.getStringExtra(EXTRA_TOKEN)?.trim()
        val extraDeviceName = intent.getStringExtra(EXTRA_DEVICE_NAME)?.trim().orEmpty()
        val extraOpenUrl = intent.getStringExtra(EXTRA_OPEN_URL)?.trim().orEmpty()
        val extraOpenLabel = intent.getStringExtra(EXTRA_OPEN_LABEL)?.trim().orEmpty()
        val extraActionHome = intent.getBooleanExtra(EXTRA_ACTION_HOME, false)

        if (extraServer.isNotEmpty()) {
            val normalized = TvPrefs.normalizeServerUrl(extraServer)
            if (TvWebActions.isAllowedUrl(normalized) && normalized != prefs.serverUrl) {
                prefs.serverUrl = normalized
                configChanged = true
            }
        }
        if (extraToken != null && extraToken != prefs.token) {
            prefs.token = extraToken
            configChanged = true
        }
        if (extraDeviceName.isNotEmpty() && extraDeviceName != prefs.deviceName) {
            prefs.deviceName = extraDeviceName
            configChanged = true
        }

        if (TvWebActions.isAllowedUrl(extraOpenUrl)) {
            intentPendingOpenUrl = extraOpenUrl to extraOpenLabel.ifEmpty { extraOpenUrl }
            intentPendingHome = false
        } else if (extraActionHome) {
            intentPendingHome = true
            intentPendingOpenUrl = null
        }

        intent.removeExtra(EXTRA_OPEN_URL)
        intent.removeExtra(EXTRA_OPEN_LABEL)
        intent.removeExtra(EXTRA_ACTION_HOME)

        return configChanged
    }

    private fun applyPairingConfig(payload: PairingPayload) {
        prefs.serverUrl = payload.serverUrl
        prefs.token = payload.token
        if (payload.deviceName.isNotBlank()) {
            prefs.deviceName = payload.deviceName
        }
        stopPairingServer()
        refreshStandbyMetadata()
        TvBackgroundService.reconfigure(this)
        if (previousScreenBeforePairing == Screen.BROWSER && currentUrl.isNotBlank()) {
            showBrowserScreen()
            showHudToast("Connected as ${prefs.deviceName}")
        } else {
            showStandbyScreen()
        }
    }

    private fun showPairingScreen(canCancel: Boolean) {
        currentScreen = Screen.PAIRING
        layoutPairing.visibility = View.VISIBLE
        layoutStandby.visibility = View.GONE
        layoutBrowser.visibility = View.GONE

        tvPairingDeviceId.text = prefs.deviceId
        etDeviceName.setText(prefs.deviceName)
        etServerUrl.setText(prefs.serverUrl)
        etToken.setText(prefs.token)
        tvPairingError.visibility = View.GONE
        btnManualCancel.visibility = if (canCancel && prefs.isConfigured) View.VISIBLE else View.GONE

        startPairingServer()
        btnManualConnect.requestFocus()
    }

    private fun cancelPairing() {
        if (!prefs.isConfigured) return
        stopPairingServer()
        if (previousScreenBeforePairing == Screen.BROWSER && currentUrl.isNotBlank()) {
            showBrowserScreen()
        } else {
            showStandbyScreen()
        }
    }

    private fun startPairingServer() {
        stopPairingServer()
        val server = TvPairingServer(
            currentServerUrlProvider = { prefs.serverUrl },
            currentDeviceNameProvider = { prefs.deviceName },
            onPaired = { payload ->
                runOnUiThread {
                    applyPairingConfig(payload)
                }
            },
        )
        if (!server.start()) {
            tvPairingUrl.text = "Use Manual Setup on the right"
            tvPairingPin.visibility = View.GONE
            imgPairingQr.setImageDrawable(null)
            return
        }
        pairingServer = server

        val addrs = TvPairingServer.discoverLocalAddresses()
        val primaryIp = addrs.lanIp
        val pinFormatted = if (server.pin.length == 6) {
            "${server.pin.substring(0, 3)} ${server.pin.substring(3)}"
        } else {
            server.pin
        }
        tvPairingPin.visibility = View.VISIBLE
        tvPairingPin.text = "PIN: $pinFormatted"

        if (primaryIp != null) {
            val baseUrl = "http://$primaryIp:${server.port}"
            val qrUrl = "$baseUrl/?pin=${server.pin}"
            tvPairingUrl.text = baseUrl
            imgPairingQr.setImageBitmap(QrCodeGenerator.generate(qrUrl, 512))
        } else {
            tvPairingUrl.text = "No Wi-Fi IP detected — use Manual Setup"
            imgPairingQr.setImageDrawable(null)
        }

        val tsIp = addrs.tailscaleIp
        if (tsIp != null && tsIp != primaryIp) {
            tvPairingTailscale.text = "Tailscale: http://$tsIp:${server.port}"
            tvPairingTailscale.visibility = View.VISIBLE
        } else {
            tvPairingTailscale.visibility = View.GONE
        }
    }

    private fun stopPairingServer() {
        pairingServer?.stop()
        pairingServer = null
    }

    private fun showStandbyScreen() {
        currentScreen = Screen.STANDBY
        stopPairingServer()
        setControlOverlayVisible(false)
        layoutPairing.visibility = View.GONE
        layoutStandby.visibility = View.VISIBLE
        layoutBrowser.visibility = View.GONE

        refreshStandbyMetadata()
        updateConnectionUi()
        renderRecentUrls()
        btnStandbySettings.requestFocus()
    }

    private fun showBrowserScreen() {
        currentScreen = Screen.BROWSER
        stopPairingServer()
        layoutPairing.visibility = View.GONE
        layoutStandby.visibility = View.GONE
        layoutBrowser.visibility = View.VISIBLE
        updateOverlayMeta()
    }

    private fun refreshStandbyMetadata() {
        val server = prefs.serverUrl.ifBlank { "Not configured" }
        tvStandbyMeta.text = "${prefs.deviceName} · ${prefs.deviceId} · $server"
    }

    private fun updateConnectionUi() {
        val (bgRes, textColorRes, label) = when (lastConnectionState) {
            ConnectionState.CONNECTED -> Triple(R.drawable.bg_tv_pill_ok, R.color.tv_ok, "Connected")
            ConnectionState.CONNECTING -> Triple(R.drawable.bg_tv_pill_warn, R.color.tv_warn, "Connecting…")
            ConnectionState.RECONNECTING -> Triple(R.drawable.bg_tv_pill_warn, R.color.tv_warn, lastConnectionDetail.ifBlank { "Reconnecting…" })
            ConnectionState.ERROR -> Triple(R.drawable.bg_tv_pill_err, R.color.tv_err, lastConnectionDetail.ifBlank { "Error" })
            ConnectionState.IDLE -> Triple(R.drawable.bg_tv_pill_warn, R.color.tv_warn, "Standby")
        }
        tvStatusPill.setBackgroundResource(bgRes)
        tvStatusPill.setTextColor(ContextCompat.getColor(this, textColorRes))
        tvStatusPill.text = label
    }

    private fun renderRecentUrls() {
        val items = prefs.recentUrls
        recentListContainer.removeAllViews()
        if (items.isEmpty()) {
            tvRecentEmpty.visibility = View.VISIBLE
            return
        }
        tvRecentEmpty.visibility = View.GONE
        val inflater = LayoutInflater.from(this)
        for (item in items) {
            val row = inflater.inflate(R.layout.item_recent_url, recentListContainer, false)
            row.findViewById<TextView>(R.id.tvRecentLabel).text = item.label
            row.findViewById<TextView>(R.id.tvRecentUrl).text = item.url
            row.setOnClickListener {
                openUrlInBrowser(item.url, item.label)
            }
            recentListContainer.addView(row)
        }
    }

    private fun openUrlInBrowser(url: String, label: String) {
        val cleanUrl = url.trim()
        if (!TvWebActions.isAllowedUrl(cleanUrl)) {
            showHudToast("Blocked unsupported URL")
            return
        }
        val displayLabel = label.trim().ifEmpty { cleanUrl }
        prefs.addRecentUrl(cleanUrl, displayLabel)
        currentUrl = cleanUrl
        showBrowserScreen()
        setControlOverlayVisible(false)
        webView.loadUrl(cleanUrl)
        updateOverlayMeta()
        showHudToast("Opened: $displayLabel")
    }

    private fun handleRemoteEvent(event: TvEvent) {
        when (event) {
            is TvEvent.OpenUrl -> {
                openUrlInBrowser(event.url, event.label)
            }

            is TvEvent.BrowserAction -> {
                handleBrowserAction(event)
            }
        }
    }

    private fun handleBrowserAction(event: TvEvent.BrowserAction) {
        when (event.action) {
            "scroll_down", "scroll_up", "scroll_top", "scroll_bottom" -> {
                if (currentScreen != Screen.BROWSER) return
                webView.evaluateJavascript(TvWebActions.buildScrollJs(event.action, event.amount), null)
                val msg = when (event.action) {
                    "scroll_down" -> "Scrolled down"
                    "scroll_up" -> "Scrolled up"
                    "scroll_top" -> "Scrolled to top"
                    else -> "Scrolled to bottom"
                }
                showHudToast(msg)
            }

            "scroll_by" -> {
                if (currentScreen != Screen.BROWSER) return
                webView.evaluateJavascript(TvWebActions.buildScrollByJs(event.dx, event.dy), null)
            }

            "pointer_move" -> {
                if (currentScreen != Screen.BROWSER) return
                pointerOverlay.moveBy(event.dx, event.dy)
            }

            "pointer_click" -> {
                if (currentScreen != Screen.BROWSER) return
                val (px, py) = pointerOverlay.snapToTarget()
                pointerOverlay.triggerClickPulse()
                dispatchSyntheticClick(px, py)
            }

            "input_text" -> {
                if (currentScreen != Screen.BROWSER) return
                webView.evaluateJavascript(TvWebActions.buildInputTextJs(event.text, event.submit), null)
                showHudToast(if (event.submit) "Submitted text" else "Typed text")
            }

            "zoom_in", "zoom_out", "zoom_reset", "zoom_set" -> {
                val next = TvWebActions.nextZoom(prefs.zoomPercent, event.action, event.zoomPercent)
                updateZoom(next)
            }

            "click" -> {
                if (currentScreen != Screen.BROWSER) return
                val targetDesc = event.text.ifBlank { event.selector }.ifBlank { "element" }
                webView.evaluateJavascript(TvWebActions.buildClickJs(event.selector, event.text)) { result ->
                    if (result?.contains("clicked") == true) {
                        showHudToast("Clicked: $targetDesc")
                    } else {
                        showHudToast("Not found: $targetDesc")
                    }
                }
            }

            "back" -> {
                if (currentScreen == Screen.BROWSER && webView.canGoBack()) {
                    webView.goBack()
                    showHudToast("Back")
                }
            }

            "forward" -> {
                if (currentScreen == Screen.BROWSER && webView.canGoForward()) {
                    webView.goForward()
                    showHudToast("Forward")
                }
            }

            "reload", "refresh" -> {
                if (currentScreen == Screen.BROWSER) {
                    webView.reload()
                    showHudToast("Reloading")
                }
            }

            "home" -> {
                showStandbyScreen()
            }

            "desktop_mode" -> {
                if (!prefs.desktopMode) {
                    toggleDesktopMode()
                }
            }

            "mobile_mode" -> {
                if (prefs.desktopMode) {
                    toggleDesktopMode()
                }
            }

            "toggle_desktop" -> {
                toggleDesktopMode()
            }

            "display_mode" -> {
                val incomingPicture = event.picture
                if (incomingPicture != null) {
                    val mode = TvDisplayMode.presetFromKey(event.text) ?: TvDisplayMode.CUSTOM
                    val clamped = incomingPicture.clamped()
                    prefs.displayMode = mode
                    prefs.pictureSettings = clamped
                    applyPictureSettings(clamped)
                    updateOverlayMeta()
                    if (mode == TvDisplayMode.CUSTOM) {
                        val contrastPct = (clamped.contrast * 100f).roundToInt()
                        val brightnessInt = clamped.brightness.roundToInt()
                        val brightnessSigned = if (brightnessInt > 0) "+$brightnessInt" else "$brightnessInt"
                        val satPct = (clamped.saturation * 100f).roundToInt()
                        showHudToast("Picture: C ${contrastPct}% · B $brightnessSigned · S ${satPct}%")
                    } else {
                        showHudToast("Display: ${mode.label}")
                    }
                } else {
                    val raw = event.text.trim()
                    val nextMode = if (raw.isEmpty() || raw.equals("cycle", ignoreCase = true)) {
                        prefs.displayMode.next()
                    } else {
                        TvDisplayMode.presetFromKey(raw) ?: TvDisplayMode.STANDARD
                    }
                    setDisplayMode(nextMode)
                }
            }
        }
    }

    private fun dispatchSyntheticClick(px: Float, py: Float) {
        val downTime = SystemClock.uptimeMillis()
        val down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, px, py, 0)
        try {
            webView.dispatchTouchEvent(down)
        } finally {
            down.recycle()
        }

        mainHandler.postDelayed({
            if (isFinishing || isDestroyed) return@postDelayed
            val upTime = SystemClock.uptimeMillis()
            val up = MotionEvent.obtain(downTime, upTime, MotionEvent.ACTION_UP, px, py, 0)
            try {
                webView.dispatchTouchEvent(up)
            } finally {
                up.recycle()
            }
        }, SYNTHETIC_CLICK_HOLD_MS)
    }

    private fun updateZoom(percent: Int) {
        val clamped = TvWebActions.clampZoom(percent)
        prefs.zoomPercent = clamped
        if (currentScreen == Screen.BROWSER) {
            applyZoomToPage(clamped)
            showHudToast("Zoom $clamped%")
        }
        updateOverlayMeta()
    }

    private fun applyZoomToPage(percent: Int) {
        webView.evaluateJavascript(TvWebActions.buildZoomJs(percent), null)
    }

    private fun applyDesktopModeSetting() {
        webView.settings.userAgentString = if (prefs.desktopMode) {
            TvWebActions.DESKTOP_USER_AGENT
        } else {
            defaultUserAgent
        }
    }

    private fun toggleDesktopMode() {
        prefs.desktopMode = !prefs.desktopMode
        applyDesktopModeSetting()
        updateOverlayMeta()
        if (currentScreen == Screen.BROWSER && currentUrl.isNotBlank()) {
            webView.reload()
            showHudToast(if (prefs.desktopMode) "Desktop mode" else "Mobile mode")
        }
    }

    private fun applyPictureSettings(settings: TvPictureSettings) {
        val matrix = settings.buildColorMatrixArray()
        val paint = if (matrix != null) {
            Paint().apply {
                colorFilter = ColorMatrixColorFilter(ColorMatrix(matrix))
            }
        } else {
            null
        }
        webView.setLayerType(View.LAYER_TYPE_HARDWARE, paint)
    }

    private fun setDisplayMode(mode: TvDisplayMode) {
        val settings = mode.defaultSettings
        prefs.displayMode = mode
        prefs.pictureSettings = settings
        applyPictureSettings(settings)
        updateOverlayMeta()
        showHudToast("Display: ${mode.label}")
    }

    private fun updateOverlayMeta() {
        val urlText = webView.url?.takeIf { it.isNotBlank() } ?: currentUrl
        tvOverlayUrl.text = urlText
        val modeLabel = if (prefs.desktopMode) "Desktop" else "Mobile"
        val displayMode = prefs.displayMode
        tvOverlayStatus.text = "${prefs.zoomPercent}% · $modeLabel · ${displayMode.shortLabel}"
        btnCtrlMode.text = getString(if (prefs.desktopMode) R.string.ctrl_desktop else R.string.ctrl_mobile)
        btnCtrlDisplay.text = "Display: ${displayMode.shortLabel}"
    }

    private fun setControlOverlayVisible(visible: Boolean, focusHome: Boolean = false) {
        controlOverlay.visibility = if (visible) View.VISIBLE else View.GONE
        if (visible) {
            updateOverlayMeta()
            if (focusHome) {
                btnCtrlHome.requestFocus()
            } else {
                btnCtrlBack.requestFocus()
            }
        }
    }

    private fun showHudToast(message: String) {
        if (currentScreen != Screen.BROWSER) return
        tvHudToast.text = message
        tvHudToast.visibility = View.VISIBLE
        mainHandler.removeCallbacks(hideHudRunnable)
        mainHandler.postDelayed(hideHudRunnable, HUD_TOAST_DURATION_MS)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            when (currentScreen) {
                Screen.BROWSER -> {
                    val overlayVisible = controlOverlay.visibility == View.VISIBLE
                    when (event.keyCode) {
                        KeyEvent.KEYCODE_MENU,
                        KeyEvent.KEYCODE_INFO,
                        KeyEvent.KEYCODE_GUIDE,
                        -> {
                            setControlOverlayVisible(!overlayVisible)
                            return true
                        }

                        KeyEvent.KEYCODE_BACK -> {
                            if (overlayVisible) {
                                setControlOverlayVisible(false)
                            } else if (webView.canGoBack()) {
                                webView.goBack()
                                showHudToast("Back")
                            } else {
                                setControlOverlayVisible(true, focusHome = true)
                            }
                            return true
                        }

                        KeyEvent.KEYCODE_DPAD_DOWN -> {
                            if (!overlayVisible) {
                                webView.evaluateJavascript(TvWebActions.buildScrollJs("scroll_down", 0.65), null)
                                return true
                            }
                        }

                        KeyEvent.KEYCODE_DPAD_UP -> {
                            if (!overlayVisible) {
                                webView.evaluateJavascript(TvWebActions.buildScrollJs("scroll_up", 0.65), null)
                                return true
                            }
                        }
                    }
                }

                Screen.PAIRING -> {
                    if (event.keyCode == KeyEvent.KEYCODE_BACK && prefs.isConfigured) {
                        cancelPairing()
                        return true
                    }
                }

                Screen.STANDBY -> Unit
            }
        }
        return super.dispatchKeyEvent(event)
    }

    companion object {
        const val EXTRA_SERVER_URL = "server_url"
        const val EXTRA_TOKEN = "token"
        const val EXTRA_DEVICE_NAME = "device_name"
        const val EXTRA_OPEN_URL = "open_url"
        const val EXTRA_OPEN_LABEL = "open_label"
        const val EXTRA_ACTION_HOME = "action_home"

        private const val HUD_TOAST_DURATION_MS = 2_200L
        private const val SYNTHETIC_CLICK_HOLD_MS = 35L
    }
}
