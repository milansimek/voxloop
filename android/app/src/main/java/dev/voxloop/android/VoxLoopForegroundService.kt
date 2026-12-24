package dev.voxloop.android

import android.Manifest
import android.app.ActivityOptions
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.PixelFormat
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.Toast
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.coroutines.coroutineContext
import okhttp3.Response
import okhttp3.sse.EventSource
import okhttp3.sse.EventSourceListener
import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.max
import kotlin.math.min

enum class ForegroundPromotionAction {
    UPDATE_NOTIFICATION_ONLY,
    START_WITH_MICROPHONE,
    START_MEDIA_PLAYBACK_ONLY,
}

object ForegroundPromotionPolicy {
    fun decide(
        sdkInt: Int,
        includeMicrophone: Boolean,
        hasMicPermission: Boolean,
        hasStartedForeground: Boolean,
        alreadyHasMicrophoneType: Boolean,
    ): ForegroundPromotionAction {
        val wantsMic = includeMicrophone && hasMicPermission
        if (wantsMic && sdkInt >= Build.VERSION_CODES.Q && hasStartedForeground && alreadyHasMicrophoneType) {
            return ForegroundPromotionAction.UPDATE_NOTIFICATION_ONLY
        }
        return if (wantsMic) {
            ForegroundPromotionAction.START_WITH_MICROPHONE
        } else {
            ForegroundPromotionAction.START_MEDIA_PLAYBACK_ONLY
        }
    }
}

data class BargeInConfig(
    val active: Boolean,
    val strictSpeaker: Boolean,
)

object BargeInPolicy {
    @Suppress("InlinedApi")
    fun isIsolatedOutputType(deviceType: Int): Boolean {
        return when (deviceType) {
            AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_USB_HEADSET,
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
            AudioDeviceInfo.TYPE_BLE_HEADSET,
            AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
            -> true
            else -> false
        }
    }

    fun resolve(mode: String?, isHeadsetConnected: Boolean): BargeInConfig {
        return when (VoxLoopPrefs.normalizeBargeInMode(mode)) {
            VoxLoopPrefs.BARGE_IN_MODE_OFF -> BargeInConfig(active = false, strictSpeaker = false)
            VoxLoopPrefs.BARGE_IN_MODE_ALWAYS -> BargeInConfig(active = true, strictSpeaker = !isHeadsetConnected)
            else -> BargeInConfig(active = isHeadsetConnected, strictSpeaker = false)
        }
    }
}

/**
 * Observes [AudioManager.AudioDeviceCallback] to detect connected headphones/earbuds/headsets
 * without changing audio routing or touching Bluetooth A2DP quality.
 */
class IsolatedOutputDetector(
    context: Context,
    private val mainHandler: Handler,
    private val onHeadsetChanged: (Boolean) -> Unit,
) {
    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val registered = AtomicBoolean(false)
    @Volatile private var headsetConnected: Boolean = false

    val isHeadsetConnected: Boolean
        get() = headsetConnected

    private val deviceCallback = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
            refresh()
        }

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) {
            refresh()
        }
    }

    fun start() {
        if (registered.compareAndSet(false, true)) {
            runCatching {
                audioManager.registerAudioDeviceCallback(deviceCallback, mainHandler)
            }.onFailure { err ->
                Log.w(TAG, "Failed registering AudioDeviceCallback", err)
                registered.set(false)
            }
        }
        refresh(forceNotify = true)
    }

    fun stop() {
        if (registered.compareAndSet(true, false)) {
            runCatching {
                audioManager.unregisterAudioDeviceCallback(deviceCallback)
            }.onFailure { err ->
                Log.w(TAG, "Failed unregistering AudioDeviceCallback", err)
            }
        }
    }

    fun refresh(forceNotify: Boolean = false) {
        val connected = runCatching {
            audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                .any { BargeInPolicy.isIsolatedOutputType(it.type) }
        }.getOrDefault(false)
        val changed = connected != headsetConnected
        headsetConnected = connected
        if (changed || forceNotify) {
            onHeadsetChanged(connected)
        }
    }

    companion object {
        private const val TAG = "IsolatedOutputDetector"
    }
}

class VoxLoopForegroundService : Service() {

    private lateinit var prefs: VoxLoopPrefs
    private lateinit var apiClient: VoxLoopApiClient
    private lateinit var ttsPlayer: TtsAudioPlayer
    private lateinit var externalMediaDetector: ExternalMediaDetector
    private lateinit var isolatedOutputDetector: IsolatedOutputDetector
    private lateinit var vadRecorder: ContinuousVadRecorder
    private lateinit var manualRecorder: ManualPttRecorder
    private lateinit var notificationManager: NotificationManager
    @Volatile private var lastBargeInSignature: String = ""

    private val mainHandler = Handler(Looper.getMainLooper())
    private val coroutineErrorHandler = CoroutineExceptionHandler { _, err ->
        Log.e(TAG, "Uncaught coroutine error in VoxLoopForegroundService", err)
        emitDiagnosticAsync(
            event = "coroutine_error",
            fields = mapOf(
                "error" to (err.message?.take(240) ?: err.javaClass.simpleName),
                "exception" to err.javaClass.name,
            ),
        )
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO + coroutineErrorHandler)
    private val audioControlExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "voxloop-audio-ctrl").apply { isDaemon = true }
    }
    private val crashReportUploadInFlight = AtomicBoolean(false)
    private val foregroundPromoteLock = Any()
    @Volatile private var hasStartedForeground = false
    @Volatile private var micForegroundBlocked = false
    private var earliestVadReopenAtMs = 0L
    private val manualRecordingRequested = AtomicBoolean(false)
    private val webMicActive = AtomicBoolean(false)
    private val ourTtsPlaying = AtomicBoolean(false)
    private var floatingBubble: FloatingPttBubble? = null
    private val tempBalOverlayViews = mutableListOf<View>()
    @Volatile private var serviceDestroyed = false

    private val openUrlDeduper = RecentUrlDeduper()
    private val waitingMessages = ConcurrentHashMap<String, TrackedWaitingMessage>()
    private lateinit var notifyAutoAckTracker: NotifyAutoAckTracker
    @Volatile private var lastConfiguredServerUrl: String = ""
    private val pendingPopoverLock = Any()
    private val pendingPopoverMessages = LinkedHashMap<String, BubblePopoverMessage>()
    private val messageAgentLabelsLock = Any()
    private val messageAgentLabels = LinkedHashMap<String, String>()
    private val stickyRouter = StickyConversationRouter(STICKY_TARGET_TTL_MS)
    private val alertNotificationId = AtomicInteger(2000)

    @Volatile private var cachedSessions: List<CachedSessionInfo> = emptyList()
    @Volatile private var cachedDefaultTarget: String? = null
    @Volatile private var lastSessionsFetchElapsedMs: Long = 0L
    private val recentInteractionAtMs = ConcurrentHashMap<String, Long>()
    private val sessionsFetchInFlight = AtomicBoolean(false)

    private val liveTargetLock = Any()
    @Volatile private var liveTargetOverride: QuickPickSession? = null
    private var liveTargetProbeJob: Job? = null
    private val liveTargetUtteranceGen = AtomicLong(0L)

    private var wakeLock: PowerManager.WakeLock? = null
    private val activeEventSource = AtomicReference<EventSource?>(null)
    private var reconnectJob: Job? = null
    private var watchdogJob: Job? = null
    private var stickyExpiryJob: Job? = null
    private val vadRecoveryLock = Any()
    private var vadRecoveryJob: Job? = null
    private val webMicWatchdogLock = Any()
    private var webMicTimeoutJob: Job? = null
    private val vadHeartbeatLock = Any()
    private var vadHeartbeatJob: Job? = null
    private var vadRecoveryAttempt = 0
    private var reconnectAttempt = 0
    private val lastStreamActivityAt = AtomicLong(0L)
    @Volatile private var lastNotificationSummary = ""
    @Volatile private var lastKnownActiveSpeakerId = ""

    private val userSpeakingLock = Any()
    @Volatile private var vadSpeaking = false
    private var manualRecording = false
    private var activeTranscriptions = 0
    @Volatile private var activeRecordingStartedElapsedMs: Long = 0L
    private val activeUtteranceJobsLock = Any()
    private val activeUtteranceJobs = LinkedHashSet<Job>()

    private val pendingRecordingAttachmentLock = Any()
    private val pendingRecordingAttachmentIds = ArrayList<String>()
    private var pendingSharedTextPrefix: String? = null
    private val screenshotCaptureInFlight = AtomicBoolean(false)
    private val recordingSessionToken = AtomicLong(0L)
    @Volatile private var activeAttachmentUploadJob: Job? = null

    override fun onCreate() {
        super.onCreate()
        CrashReporter.install(this)
        activeInstance = this
        prefs = VoxLoopPrefs(this)
        lastConfiguredServerUrl = prefs.serverUrl
        syncPinnedTargetFromPrefs()
        notifyAutoAckTracker = NotifyAutoAckTracker(
            initialHeardIds = prefs.heardNotifyIds,
            onHeardIdsChanged = { ids ->
                prefs.heardNotifyIds = ids
            },
        )
        apiClient = VoxLoopApiClient()
        notificationManager = getSystemService(NotificationManager::class.java)
        createNotificationChannels()

        vadRecorder = ContinuousVadRecorder(
            audioManager = getSystemService(AudioManager::class.java),
            onStateUpdate = { phase, level ->
                if (manualRecordingRequested.get() || webMicActive.get()) return@ContinuousVadRecorder
                val wasSpeaking = vadSpeaking
                val isSpeakingNow = phase == VadPhase.SPEAKING
                if (isSpeakingNow && !wasSpeaking) {
                    activeRecordingStartedElapsedMs = SystemClock.elapsedRealtime()
                }
                VoxLoopStateBus.update { st ->
                    st.copy(vadPhase = phase, micLevel = level)
                }
                updateVadSpeaking(isSpeakingNow)
                if (isSpeakingNow && !wasSpeaking) {
                    beginLiveTargetTracking(activeRecordingStartedElapsedMs)
                } else if (!isSpeakingNow && wasSpeaking && !hasActiveTranscriptions()) {
                    clearLiveTargetTracking()
                }
                maybeUpdateNotification()
            },
            onUtteranceCaptured = { wavBytes ->
                val startedElapsedMs = activeRecordingStartedElapsedMs
                activeRecordingStartedElapsedMs = 0L
                val snap = vadRecorder.snapshotTelemetry(resetWindow = false)
                emitDiagnosticAsync(
                    event = "vad_utterance_emitted",
                    fields = mapOf(
                        "wavBytes" to wavBytes.size,
                        "noiseFloorRms" to roundMetric(snap.noiseFloorRms),
                        "onsetThreshold" to roundMetric(snap.onsetThreshold),
                    ),
                )
                submitCapturedUtterance(
                    wavBytes = wavBytes,
                    isPtt = false,
                    recordingStartedElapsedMs = startedElapsedMs,
                )
            },
            onError = { errMsg ->
                activeRecordingStartedElapsedMs = 0L
                clearLiveTargetTracking()
                VoxLoopStateBus.update { it.copy(error = errMsg, vadPhase = VadPhase.IDLE, micLevel = 0f) }
                updateVadSpeaking(false)
                maybeUpdateNotification()
            },
            onInterrupted = { reason ->
                val snap = vadRecorder.snapshotTelemetry(resetWindow = false)
                emitDiagnosticAsync(
                    event = "vad_interrupted",
                    fields = mapOf(
                        "reason" to (snap.lastInterruptionDetail ?: reason),
                        "deadFrames" to snap.deadFrames,
                        "silenced" to snap.silenced,
                        "evicted" to snap.evicted,
                        "recordingState" to snap.recordingState,
                        "framesRead" to snap.framesRead,
                        "recentPeakRms" to roundMetric(snap.recentPeakRms),
                    ),
                )
                scheduleVadRecovery(reason)
            },
            onAudioActive = {
                synchronized(vadRecoveryLock) {
                    vadRecoveryAttempt = 0
                }
                VoxLoopStateBus.update { st ->
                    if (st.error?.startsWith("Microphone ") == true) {
                        st.copy(error = null)
                    } else {
                        st
                    }
                }
            },
            onEarlySpeechSample = { wavBytes ->
                handleEarlySpeechSample(wavBytes)
            },
        )

        manualRecorder = ManualPttRecorder(
            onLevelUpdate = { level ->
                if (!manualRecordingRequested.get()) return@ManualPttRecorder
                VoxLoopStateBus.update { st ->
                    if (st.manualRecording) st.copy(micLevel = level) else st
                }
            },
            onMaxDurationReached = { pcm ->
                if (manualRecordingRequested.compareAndSet(true, false)) {
                    val startedElapsedMs = activeRecordingStartedElapsedMs
                    runOnAudioExecutor {
                        finishManualCaptureLocked(
                            pcm = pcm,
                            sendIfLongEnough = true,
                            recordingStartedElapsedMs = startedElapsedMs,
                        )
                    }
                }
            },
            onError = { errMsg ->
                Log.w(TAG, "Manual PTT error: $errMsg")
                manualRecordingRequested.set(false)
                activeRecordingStartedElapsedMs = 0L
                recordingSessionToken.incrementAndGet()
                clearPendingRecordingAttachments()
                clearLiveTargetTracking()
                updateManualRecording(false)
                VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f, error = errMsg) }
                runOnAudioExecutor {
                    scheduleVadReopenSettleLocked(HAL_REOPEN_SETTLE_MS)
                    if (prefs.alwaysListening && hasMicPermission() && !webMicActive.get() && !micForegroundBlocked) {
                        syncVadRecorderLocked(wantMic = true, fromRecovery = false)
                    }
                }
                maybeUpdateNotification(force = true)
            },
            onEarlySpeechSample = { wavBytes ->
                handleEarlySpeechSample(wavBytes)
            },
        )

        ttsPlayer = TtsAudioPlayer(
            context = this,
            apiClient = apiClient,
            getServerUrl = { prefs.serverUrl },
            getToken = { prefs.token },
            onPlayingChanged = { playing, messageId ->
                val prevPlaying = ourTtsPlaying.getAndSet(playing)
                vadRecorder.setTtsPlaying(playing)
                if (prevPlaying != playing) {
                    emitDiagnosticAsync(
                        event = "tts_gate_changed",
                        fields = mapOf("playing" to playing),
                    )
                }
                val agentLabel = if (playing) resolvePlayingAgentLabel(messageId) else null
                VoxLoopStateBus.update {
                    it.copy(
                        isPlayingTts = playing,
                        playingMessageId = if (playing) messageId else null,
                        playingAgentLabel = agentLabel,
                    )
                }
                if (playing && messageId != null) {
                    val pendingPopover = takePendingPopover(messageId)
                    mainHandler.post {
                        val bubble = floatingBubble ?: return@post
                        if (pendingPopover != null &&
                            prefs.floatingBubbleEnabled &&
                            prefs.bubbleReplyPopoverEnabled
                        ) {
                            bubble.showReplyPopover(pendingPopover, expectAudio = true)
                        }
                        bubble.onMessagePlaybackStarted(messageId)
                    }
                } else if (!playing && ::externalMediaDetector.isInitialized) {
                    externalMediaDetector.refresh()
                }
                maybeUpdateNotification()
            },
            onMessageFinished = { messageId, cancelled ->
                removePendingPopover(messageId)
                mainHandler.post { floatingBubble?.onMessagePlaybackFinished(messageId) }
                handlePlaybackFinishedForAutoAck(messageId, cancelled)
            },
            initialPlaybackRate = prefs.playbackRate,
        )

        scope.launch {
            VoxLoopStateBus.playbackRate.collect { rate ->
                if (rate != null) {
                    ttsPlayer.setPlaybackRate(rate)
                }
            }
        }

        externalMediaDetector = ExternalMediaDetector(
            context = this,
            isOurTtsPlaying = { ourTtsPlaying.get() },
            onExternalMediaChanged = { active ->
                val hold = prefs.pauseDuringMediaPlayback && active
                ttsPlayer.setExternalMediaPlaying(hold)
                mainHandler.post { floatingBubble?.setMediaPausedIndicator(hold) }
            },
        )
        externalMediaDetector.start()

        isolatedOutputDetector = IsolatedOutputDetector(
            context = this,
            mainHandler = mainHandler,
            onHeadsetChanged = {
                syncBargeInConfig()
            },
        )
        isolatedOutputDetector.start()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                prefs.alwaysListening = false
                prefs.backgroundServiceEnabled = false
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                micForegroundBlocked = false
            }
            ACTION_TOGGLE_LISTEN -> {
                val next = !prefs.alwaysListening
                if (next && !hasMicPermission()) {
                    VoxLoopStateBus.update {
                        it.copy(error = "Grant Microphone permission in VoxLoop to enable Hands-Free Listening.")
                    }
                } else {
                    prefs.alwaysListening = next
                    if (next) {
                        micForegroundBlocked = false
                        updateWebMicActiveState(active = false, resumeVadIfNeeded = false)
                    }
                }
            }
            ACTION_SET_LISTENING -> {
                val enabled = intent.getBooleanExtra(EXTRA_ENABLED, false)
                if (enabled && !hasMicPermission()) {
                    VoxLoopStateBus.update {
                        it.copy(error = "Microphone permission required.")
                    }
                } else {
                    prefs.alwaysListening = enabled
                    if (enabled) {
                        micForegroundBlocked = false
                        updateWebMicActiveState(active = false, resumeVadIfNeeded = false)
                    }
                }
            }
            ACTION_SET_FLOATING_BUBBLE -> {
                val enabled = intent.getBooleanExtra(EXTRA_ENABLED, true)
                prefs.floatingBubbleEnabled = enabled
                if (enabled) {
                    micForegroundBlocked = false
                }
            }
            ACTION_TOGGLE_FLOATING_BUBBLE -> {
                val next = !prefs.floatingBubbleEnabled
                if (next && !Settings.canDrawOverlays(this)) {
                    prefs.floatingBubbleEnabled = false
                    mainHandler.post {
                        Toast.makeText(
                            this,
                            "Enable 'Display over other apps' in VoxLoop Settings.",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                } else {
                    prefs.floatingBubbleEnabled = next
                    if (next) {
                        micForegroundBlocked = false
                    }
                }
            }
            ACTION_RECONFIGURE -> {
                // Reload prefs below and reconnect if server URL or token changed.
                micForegroundBlocked = false
                lastKnownActiveSpeakerId = ""
                val currentServerUrl = prefs.serverUrl
                if (currentServerUrl.isEmpty() ||
                    (lastConfiguredServerUrl.isNotEmpty() && currentServerUrl != lastConfiguredServerUrl)
                ) {
                    notifyAutoAckTracker.clear()
                    prefs.clearPinnedTarget()
                    clearMessageAgentLabels()
                }
                lastConfiguredServerUrl = currentServerUrl
                cachedDefaultTarget = null
                recentInteractionAtMs.clear()
                clearStickyTarget()
                syncPinnedTargetFromPrefs()
                ttsPlayer.setPlaybackRate(prefs.playbackRate)
            }
            ACTION_SET_WEB_MIC_ACTIVE -> {
                val active = intent.getBooleanExtra(EXTRA_WEB_MIC_ACTIVE, false)
                updateWebMicActiveState(active = active, resumeVadIfNeeded = false)
            }
            ACTION_SET_PINNED_TARGET -> {
                val peer = intent.getStringExtra(EXTRA_PINNED_PEER).orEmpty()
                val label = intent.getStringExtra(EXTRA_PINNED_LABEL).orEmpty()
                val source = intent.getStringExtra(EXTRA_PINNED_SOURCE)
                setPinnedTarget(peer, label, source)
                if (hasStartedForeground) {
                    return START_STICKY
                }
            }
            ACTION_CLEAR_PINNED_TARGET -> {
                clearPinnedTarget()
                if (hasStartedForeground) {
                    return START_STICKY
                }
            }
            ACTION_CANCEL_HANDS_FREE -> {
                if (hasStartedForeground) {
                    cancelHandsFreeUtterance()
                    return START_STICKY
                }
            }
            ACTION_STOP_TTS -> {
                if (hasStartedForeground) {
                    stopTtsPlayback(clearQueue = intent.getBooleanExtra(EXTRA_CLEAR_QUEUE, true))
                    return START_STICKY
                }
            }
        }

        if (!prefs.isConfigured()) {
            if (lastConfiguredServerUrl.isNotEmpty()) {
                notifyAutoAckTracker.clear()
                prefs.clearPinnedTarget()
                syncPinnedTargetFromPrefs()
                clearMessageAgentLabels()
                lastConfiguredServerUrl = ""
            }
            promoteToForeground(includeMicrophone = false, trigger = "unconfigured")
            VoxLoopStateBus.update {
                it.copy(
                    serviceRunning = true,
                    connected = false,
                    alwaysListening = false,
                    micForegroundBlocked = false,
                    floatingBubbleVisible = false,
                    error = "Configure VoxLoop Server URL in Settings.",
                )
            }
            cancelManualRecording()
            stopListeningInternal("unconfigured")
            syncVadHeartbeat()
            syncFloatingBubble()
            closeEventStream()
            maybeUpdateNotification(force = true)
            return START_STICKY
        }

        val isSharedRecordingAction = intent?.action == ACTION_START_SHARED_RECORDING
        if (lastConfiguredServerUrl.isEmpty()) {
            lastConfiguredServerUrl = prefs.serverUrl
        }
        val wantVad = prefs.alwaysListening && hasMicPermission()
        val wantBubble = prefs.floatingBubbleEnabled && Settings.canDrawOverlays(this)
        val wantMicFgType = hasMicPermission() &&
            (wantVad || wantBubble || manualRecordingRequested.get() || isSharedRecordingAction)
        val startActionName = intent?.action ?: "null"
        val micFgReady = promoteToForeground(
            includeMicrophone = wantMicFgType,
            trigger = "onStartCommand:$startActionName",
        )
        acquireWakeLock()

        emitDiagnosticAsync(
            event = "service_start",
            fields = mapOf(
                "action" to startActionName,
                "appVersion" to BuildConfig.VERSION_NAME,
                "versionCode" to BuildConfig.VERSION_CODE,
                "alwaysListening" to prefs.alwaysListening,
                "hasMicPermission" to hasMicPermission(),
                "micForegroundBlocked" to micForegroundBlocked,
            ),
        )
        flushPendingCrashReportIfNeeded()

        VoxLoopStateBus.update {
            it.copy(
                serviceRunning = true,
                alwaysListening = wantVad,
                micForegroundBlocked = micForegroundBlocked,
                error = if (micForegroundBlocked) {
                    VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR
                } else {
                    null
                },
            )
        }

        syncVadRecorder(wantVad && micFgReady)
        syncBargeInConfig()
        syncVadHeartbeat()
        syncExternalMediaGate()
        syncFloatingBubble()
        if (!prefs.autoPlayAudio) {
            val hadQueuedAudio = ttsPlayer.hasActiveOrQueuedItems()
            clearPendingPopovers()
            ttsPlayer.clearAll()
            if (hadQueuedAudio) {
                mainHandler.post { floatingBubble?.onMessagePlaybackFinished(messageId = null) }
            }
        }
        if (intent?.action == ACTION_RECONFIGURE || activeEventSource.get() == null) {
            reconnectAttempt = 0
            connectEventStream()
        } else {
            val explicitAutoPlayClaim = intent?.getBooleanExtra(EXTRA_CLAIM_ACTIVE_SPEAKER, false) == true
            val isStartAction = intent?.action == ACTION_START
            if (ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                    autoPlayAudio = prefs.autoPlayAudio,
                    isAppInForeground = VoxLoopStateBus.isAppInForeground,
                    isActiveSpeaker = VoxLoopStateBus.state.value.isActiveSpeaker,
                    explicitAutoPlayEnabled = explicitAutoPlayClaim,
                    isStartAction = isStartAction,
                    lastKnownActiveSpeakerId = lastKnownActiveSpeakerId,
                )
            ) {
                claimActiveSpeakerAsync("service start")
            }
        }
        if (intent?.action == ACTION_STOP_MANUAL_RECORDING_AND_SEND) {
            stopManualRecordingAndSend()
        } else if (intent?.action == ACTION_CANCEL_HANDS_FREE) {
            cancelHandsFreeUtterance()
        } else if (intent?.action == ACTION_STOP_TTS) {
            stopTtsPlayback(clearQueue = intent.getBooleanExtra(EXTRA_CLEAR_QUEUE, true))
        } else if (isSharedRecordingAction) {
            val sharedUri = intent?.data ?: intent?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
            val sharedMime = intent?.getStringExtra(EXTRA_SHARED_MIME)
            val sharedTextPrefix = intent?.getStringExtra(EXTRA_SHARED_TEXT_PREFIX)
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
            if (sharedUri != null) {
                startRecordingWithSharedFile(sharedUri, sharedMime, sharedTextPrefix)
            } else if (sharedTextPrefix != null) {
                startRecordingWithSharedText(sharedTextPrefix)
            }
        }
        maybeUpdateNotification(force = true)

        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        if (activeInstance === this) {
            activeInstance = null
        }
        serviceDestroyed = true
        mainHandler.removeCallbacksAndMessages(null)
        hasStartedForeground = false
        micForegroundBlocked = false
        cancelVadHeartbeat()
        cancelWebMicWatchdog()
        webMicActive.set(false)
        removeAllTempBalOverlays()
        clearPendingPopovers()
        clearMessageAgentLabels()
        clearLiveTargetTracking()
        hideFloatingBubbleImmediate()
        manualRecordingRequested.set(false)
        clearPendingRecordingAttachments()
        cancelVadRecovery(resetBackoff = true)
        val teardownFuture = submitOnAudioExecutor {
            manualRecorder.cancel()
            stopListeningLocked("service_destroy")
        }
        if (teardownFuture != null) {
            runCatching { teardownFuture.get(AUDIO_TEARDOWN_WAIT_MS, TimeUnit.MILLISECONDS) }
        }
        runCatching { manualRecorder.cancel() }
        runCatching { vadRecorder.stop() }
        audioControlExecutor.shutdownNow()
        closeEventStream()
        clearStickyTarget()
        if (::isolatedOutputDetector.isInitialized) {
            isolatedOutputDetector.stop()
        }
        if (::externalMediaDetector.isInitialized) {
            externalMediaDetector.stop()
        }
        if (::ttsPlayer.isInitialized) {
            ttsPlayer.release()
        }
        if (::apiClient.isInitialized) {
            apiClient.shutdown()
        }
        releaseWakeLock()
        lastKnownActiveSpeakerId = ""
        scope.cancel()
        VoxLoopStateBus.reset()
        super.onDestroy()
    }

    fun startManualRecording(): Boolean {
        if (!prefs.isConfigured()) {
            VoxLoopStateBus.update { it.copy(error = "Configure VoxLoop Server URL in Settings.") }
            return false
        }
        if (!hasMicPermission()) {
            val msg = "Grant Microphone permission in VoxLoop to use Push-to-Talk."
            VoxLoopStateBus.update { it.copy(error = msg) }
            mainHandler.post {
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
            }
            return false
        }
        if (!manualRecordingRequested.compareAndSet(false, true)) {
            return true
        }
        cancelVadRecovery(resetBackoff = true)
        recordingSessionToken.incrementAndGet()
        clearPendingRecordingAttachments()

        activeRecordingStartedElapsedMs = SystemClock.elapsedRealtime()
        if (ActiveSpeakerPolicy.shouldClaimOnManualPtt(
                autoPlayAudio = prefs.autoPlayAudio,
                isActiveSpeaker = VoxLoopStateBus.state.value.isActiveSpeaker,
            )
        ) {
            claimActiveSpeakerAsync("manual PTT start")
        }
        updateManualRecording(true)
        VoxLoopStateBus.update {
            it.copy(
                manualRecording = true,
                vadPhase = VadPhase.IDLE,
                micLevel = 0f,
                error = null,
            )
        }
        beginLiveTargetTracking(activeRecordingStartedElapsedMs)
        maybeUpdateNotification(force = true)

        runOnAudioExecutor {
            if (serviceDestroyed || !manualRecordingRequested.get()) return@runOnAudioExecutor

            // Pause Always-Listening VAD temporarily so there is zero double-capture.
            if (vadRecorder.isRunning()) {
                vadRecorder.stop()
                emitDiagnosticAsync(
                    event = "vad_stopped",
                    fields = mapOf("reason" to "manual_ptt_start"),
                )
                updateVadSpeaking(false)
            }

            val micFgReady = runCatching {
                promoteToForeground(includeMicrophone = true, trigger = "startManualRecording")
            }
                .getOrDefault(false)
            if (!micFgReady) {
                manualRecordingRequested.set(false)
                activeRecordingStartedElapsedMs = 0L
                recordingSessionToken.incrementAndGet()
                clearPendingRecordingAttachments()
                clearLiveTargetTracking()
                updateManualRecording(false)
                VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f) }
                maybeUpdateNotification(force = true)
                return@runOnAudioExecutor
            }

            val started = manualRecorder.start()
            if (!started) {
                manualRecordingRequested.set(false)
                activeRecordingStartedElapsedMs = 0L
                recordingSessionToken.incrementAndGet()
                clearPendingRecordingAttachments()
                clearLiveTargetTracking()
                updateManualRecording(false)
                VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f) }
                scheduleVadReopenSettleLocked(HAL_REOPEN_SETTLE_MS)
                if (prefs.alwaysListening && hasMicPermission() && !webMicActive.get() && !micForegroundBlocked) {
                    syncVadRecorderLocked(wantMic = true, fromRecovery = false)
                }
                maybeUpdateNotification(force = true)
            }
        }
        return true
    }

    fun stopManualRecordingAndSend() {
        if (!manualRecordingRequested.compareAndSet(true, false)) {
            return
        }
        val startedElapsedMs = activeRecordingStartedElapsedMs
        // Update UI state immediately on release while the 220ms post-release tail captures.
        VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f) }
        maybeUpdateNotification(force = true)
        runOnAudioExecutor {
            val pcm = manualRecorder.stopAndCollectPcm(ManualPttRecorder.DEFAULT_RELEASE_TAIL_MS)
            finishManualCaptureLocked(
                pcm = pcm,
                sendIfLongEnough = true,
                recordingStartedElapsedMs = startedElapsedMs,
            )
        }
    }

    fun cancelManualRecording() {
        if (!manualRecordingRequested.compareAndSet(true, false)) {
            return
        }
        activeRecordingStartedElapsedMs = 0L
        recordingSessionToken.incrementAndGet()
        clearPendingRecordingAttachments(clearShared = true)
        clearLiveTargetTracking()
        updateManualRecording(false)
        VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f) }
        maybeUpdateNotification(force = true)
        runOnAudioExecutor {
            manualRecorder.cancel()
            finishManualCaptureLocked(
                pcm = ShortArray(0),
                sendIfLongEnough = false,
                recordingStartedElapsedMs = 0L,
            )
        }
    }

    private fun finishManualCaptureLocked(
        pcm: ShortArray,
        sendIfLongEnough: Boolean,
        recordingStartedElapsedMs: Long,
    ) {
        if (sendIfLongEnough) {
            if (ManualPttAudioPolicy.shouldSendCapturedPcm(pcm.size)) {
                if (ActiveSpeakerPolicy.shouldClaimOnManualPtt(
                        autoPlayAudio = prefs.autoPlayAudio,
                        isActiveSpeaker = VoxLoopStateBus.state.value.isActiveSpeaker,
                    )
                ) {
                    claimActiveSpeakerAsync("manual PTT send")
                }
                val wav = WavEncoder.encodePcm16MonoWav(pcm, VadStateMachine.SAMPLE_RATE_HZ)
                val pendingUpload = activeAttachmentUploadJob
                // Keep ttsPlayer.setUserSpeaking(true) continuously across recording -> STT.
                submitCapturedUtterance(
                    wavBytes = wav,
                    isPtt = true,
                    recordingStartedElapsedMs = recordingStartedElapsedMs,
                    pendingAttachmentUploadJob = pendingUpload,
                )
            } else {
                Log.w(
                    TAG,
                    "Manual PTT clip too short/empty to send (samples=${pcm.size}, min=${ManualPttAudioPolicy.minSamples()})",
                )
                clearPendingRecordingAttachments()
                clearLiveTargetTracking()
                mainHandler.post {
                    Toast.makeText(
                        this,
                        "Recording too short — speak a bit longer.",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            }
        } else {
            clearPendingRecordingAttachments()
            clearLiveTargetTracking()
        }

        scheduleVadReopenSettleLocked(HAL_REOPEN_SETTLE_MS)

        if (!manualRecordingRequested.get()) {
            activeRecordingStartedElapsedMs = 0L
            updateManualRecording(false)
            VoxLoopStateBus.update { it.copy(manualRecording = false, micLevel = 0f) }

            if (!serviceDestroyed &&
                prefs.alwaysListening &&
                hasMicPermission() &&
                !webMicActive.get() &&
                !micForegroundBlocked
            ) {
                syncVadRecorderLocked(wantMic = true, fromRecovery = false)
            }
            maybeUpdateNotification(force = true)
        }
    }

    private fun submitCapturedUtterance(
        wavBytes: ByteArray,
        isPtt: Boolean,
        recordingStartedElapsedMs: Long,
        pendingAttachmentUploadJob: Job? = null,
    ) {
        val utteranceGen = liveTargetUtteranceGen.get()
        val initialOverride = synchronized(liveTargetLock) {
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
            liveTargetOverride
        }
        beginTranscription()
        val job = scope.launch(start = CoroutineStart.LAZY) {
            handleCapturedUtterance(
                wavBytes = wavBytes,
                isPtt = isPtt,
                recordingStartedElapsedMs = recordingStartedElapsedMs,
                pendingAttachmentUploadJob = pendingAttachmentUploadJob,
                utteranceGen = utteranceGen,
                initialOverride = initialOverride,
            )
        }
        synchronized(activeUtteranceJobsLock) {
            activeUtteranceJobs.add(job)
        }
        job.invokeOnCompletion {
            synchronized(activeUtteranceJobsLock) {
                activeUtteranceJobs.remove(job)
            }
            endTranscription()
        }
        job.start()
    }

    fun cancelHandsFreeUtterance(): Boolean {
        val prevState = VoxLoopStateBus.state.value
        val wasSpeakingBefore = vadSpeaking || prevState.vadPhase == VadPhase.SPEAKING
        val vadDiscarded = vadRecorder.cancelActiveUtterance()
        val jobsToCancel = synchronized(activeUtteranceJobsLock) {
            val copy = activeUtteranceJobs.toList()
            activeUtteranceJobs.clear()
            copy
        }
        var cancelledJob = false
        for (job in jobsToCancel) {
            if (job.isActive) {
                cancelledJob = true
                job.cancel(CancellationException("Cancelled by user"))
            }
        }
        val wasActive = vadDiscarded ||
            cancelledJob ||
            wasSpeakingBefore ||
            prevState.transcribing
        activeRecordingStartedElapsedMs = 0L
        clearLiveTargetTracking()
        updateVadSpeaking(false)
        val nextPhase = if (vadRecorder.isRunning()) {
            vadRecorder.currentPhase()
        } else {
            VadPhase.IDLE
        }
        VoxLoopStateBus.update { st ->
            st.copy(
                vadPhase = if (st.manualRecording) st.vadPhase else nextPhase,
                micLevel = if (st.manualRecording) st.micLevel else 0f,
                transcribing = false,
                lastRouteLabel = if (wasActive) "Cancelled" else st.lastRouteLabel,
                error = null,
            )
        }
        if (wasActive) {
            emitDiagnosticAsync(
                event = "hands_free_utterance_cancelled",
                fields = mapOf(
                    "vadDiscarded" to vadDiscarded,
                    "cancelledJobs" to jobsToCancel.size,
                ),
            )
        }
        maybeUpdateNotification(force = true)
        return wasActive
    }

    fun stopTtsPlayback(clearQueue: Boolean = true): Boolean {
        if (!::ttsPlayer.isInitialized) return false
        val currentId = ttsPlayer.currentMessageId()
        val hadActiveOrQueued = ttsPlayer.hasActiveOrQueuedItems() || ourTtsPlaying.get()
        if (!hadActiveOrQueued) {
            return false
        }
        if (clearQueue || currentId == null) {
            clearPendingPopovers()
            ttsPlayer.clearAll()
            ourTtsPlaying.set(false)
            vadRecorder.setTtsPlaying(false)
            VoxLoopStateBus.update {
                it.copy(
                    isPlayingTts = false,
                    playingMessageId = null,
                    playingAgentLabel = null,
                )
            }
            mainHandler.post { floatingBubble?.dismissReplyPopover(messageId = null) }
        } else {
            removePendingPopover(currentId)
            ttsPlayer.cancelMessage(currentId)
            ourTtsPlaying.set(false)
            vadRecorder.setTtsPlaying(false)
            VoxLoopStateBus.update {
                it.copy(
                    isPlayingTts = false,
                    playingMessageId = null,
                    playingAgentLabel = null,
                )
            }
            mainHandler.post { floatingBubble?.dismissReplyPopover(messageId = currentId) }
        }
        emitDiagnosticAsync(
            event = "tts_stopped_by_user",
            fields = mapOf(
                "clearQueue" to clearQueue,
                "messageId" to currentId,
            ),
        )
        maybeUpdateNotification(force = true)
        return true
    }

    private fun startRecordingWithSharedFile(
        sharedUri: Uri,
        intentMime: String?,
        textPrefix: String? = null,
    ) {
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) {
            mainHandler.post {
                Toast.makeText(this, "Configure VoxLoop Server URL before sharing.", Toast.LENGTH_SHORT).show()
            }
            return
        }

        val recordingStarted = if (manualRecordingRequested.get()) {
            true
        } else {
            startManualRecording()
        }
        if (!recordingStarted) {
            return
        }

        synchronized(pendingRecordingAttachmentLock) {
            pendingSharedTextPrefix = textPrefix
        }

        val sessionToken = recordingSessionToken.get()
        val token = prefs.token
        mainHandler.post {
            floatingBubble?.performRecordingStartHaptic()
        }

        val previousJob = activeAttachmentUploadJob
        val job = scope.launch {
            previousJob?.cancel()
            try {
                val displayFilename = SharedContentResolver.resolveDisplayFilename(
                    context = applicationContext,
                    uri = sharedUri,
                    intentMime = intentMime,
                )
                if (recordingSessionToken.get() == sessionToken) {
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "Listening with $displayFilename — speak now, tap to send!",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                }

                val payloadResult = SharedContentResolver.readSharedFilePayload(
                    context = applicationContext,
                    uri = sharedUri,
                    intentMime = intentMime,
                )
                val payload = payloadResult.getOrElse { err ->
                    val reason = ImageAttachmentEncoder.shortErrorReason(err)
                    Log.w(TAG, "Couldn't read shared file $sharedUri: $reason", err)
                    if (recordingSessionToken.get() == sessionToken) {
                        val toastMsg = if (err is FileTooLargeException) {
                            reason
                        } else {
                            "Couldn't read shared file: $reason"
                        }
                        mainHandler.post {
                            Toast.makeText(
                                this@VoxLoopForegroundService,
                                toastMsg,
                                Toast.LENGTH_LONG,
                            ).show()
                        }
                    }
                    return@launch
                }

                val uploaded = apiClient.uploadAttachment(
                    serverUrl = serverUrl,
                    token = token,
                    fileBytes = payload.bytes,
                    filename = payload.filename,
                    mime = payload.mime,
                )
                if (recordingSessionToken.get() != sessionToken) {
                    return@launch
                }
                synchronized(pendingRecordingAttachmentLock) {
                    if (!pendingRecordingAttachmentIds.contains(uploaded.id)) {
                        pendingRecordingAttachmentIds.add(uploaded.id)
                    }
                }
                VoxLoopStateBus.emitSharedAttachmentPreview(uploaded.rawJson)
                mainHandler.post {
                    floatingBubble?.setScreenshotAttached(attached = true, triggerConfirmHaptic = true)
                }
            } catch (err: Exception) {
                if (recordingSessionToken.get() == sessionToken) {
                    val reason = ImageAttachmentEncoder.shortErrorReason(err)
                    Log.w(TAG, "Shared file upload failed: $reason", err)
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "Failed to upload shared file: $reason",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                }
            }
        }
        activeAttachmentUploadJob = job
    }

    private fun startRecordingWithSharedText(textPrefix: String) {
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) {
            mainHandler.post {
                Toast.makeText(this, "Configure VoxLoop Server URL before sharing.", Toast.LENGTH_SHORT).show()
            }
            return
        }

        val recordingStarted = if (manualRecordingRequested.get()) {
            true
        } else {
            startManualRecording()
        }
        if (!recordingStarted) {
            return
        }

        synchronized(pendingRecordingAttachmentLock) {
            pendingSharedTextPrefix = textPrefix
        }
        mainHandler.post {
            floatingBubble?.performRecordingStartHaptic()
            Toast.makeText(
                this,
                "Listening with shared link/text — speak now, tap to send!",
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private fun onCameraCaptureRequested() {
        if (!RecentScreenshotFinder.hasScreenshotFolderPermission(this, prefs)) {
            mainHandler.post {
                Toast.makeText(
                    this,
                    "Pick your Screenshots folder in VoxLoop Settings → Server & Devices.",
                    Toast.LENGTH_LONG,
                ).show()
            }
            return
        }

        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) {
            mainHandler.post {
                Toast.makeText(this, "Configure VoxLoop Server URL in Settings.", Toast.LENGTH_SHORT).show()
            }
            return
        }
        if (!screenshotCaptureInFlight.compareAndSet(false, true)) {
            return
        }

        val sessionToken = recordingSessionToken.get()
        val token = prefs.token
        val job = scope.launch {
            try {
                val screenshotUri = RecentScreenshotFinder.findLatestScreenshotUri(
                    context = this@VoxLoopForegroundService,
                    prefs = prefs,
                    maxAgeMs = RecentScreenshotFinder.DEFAULT_MAX_AGE_MS,
                )
                if (screenshotUri == null) {
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "No recent screenshot in your linked folder — take a screenshot first, then tap 📷.",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                    return@launch
                }
                val encodedResult = ImageAttachmentEncoder.encodeImageUri(
                    context = this@VoxLoopForegroundService,
                    uri = screenshotUri,
                    filenameHint = "screenshot.jpg",
                    maxDimPx = ImageAttachmentEncoder.DEFAULT_MAX_DIM_PX,
                    jpegQuality = ImageAttachmentEncoder.DEFAULT_JPEG_QUALITY,
                )
                val encoded = encodedResult.getOrElse { err ->
                    val reason = ImageAttachmentEncoder.shortErrorReason(err)
                    Log.w(TAG, "Couldn't read latest screenshot: $reason", err)
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "Couldn't read screenshot: $reason",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                    return@launch
                }
                val uploaded = apiClient.uploadAttachment(
                    serverUrl = serverUrl,
                    token = token,
                    fileBytes = encoded.bytes,
                    filename = encoded.filename,
                    mime = encoded.mime,
                )
                if (recordingSessionToken.get() != sessionToken) {
                    return@launch
                }
                synchronized(pendingRecordingAttachmentLock) {
                    if (!pendingRecordingAttachmentIds.contains(uploaded.id)) {
                        pendingRecordingAttachmentIds.add(uploaded.id)
                    }
                }
                mainHandler.post {
                    floatingBubble?.setScreenshotAttached(attached = true, triggerConfirmHaptic = true)
                    Toast.makeText(
                        this@VoxLoopForegroundService,
                        "Latest screenshot attached!",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            } catch (err: Exception) {
                val reason = ImageAttachmentEncoder.shortErrorReason(err)
                Log.w(TAG, "Recent screenshot pickup/upload failed: $reason", err)
                mainHandler.post {
                    Toast.makeText(
                        this@VoxLoopForegroundService,
                        "Screenshot upload failed: $reason",
                        Toast.LENGTH_LONG,
                    ).show()
                }
            } finally {
                screenshotCaptureInFlight.set(false)
            }
        }
        activeAttachmentUploadJob = job
    }

    private fun hasAnyPendingScreenshotAttachment(): Boolean {
        val hasLocal = synchronized(pendingRecordingAttachmentLock) {
            pendingRecordingAttachmentIds.isNotEmpty()
        }
        return hasLocal || VoxLoopStateBus.hasSharedAttachments()
    }

    private fun drainPendingRecordingAttachments(): List<String> {
        return synchronized(pendingRecordingAttachmentLock) {
            if (pendingRecordingAttachmentIds.isEmpty()) {
                emptyList()
            } else {
                val copy = pendingRecordingAttachmentIds.toList()
                pendingRecordingAttachmentIds.clear()
                copy
            }
        }
    }

    private fun drainPendingSharedTextPrefix(): String? {
        return synchronized(pendingRecordingAttachmentLock) {
            val prefix = pendingSharedTextPrefix
            pendingSharedTextPrefix = null
            prefix
        }
    }

    private fun clearPendingRecordingAttachments(clearShared: Boolean = false) {
        activeAttachmentUploadJob?.cancel()
        activeAttachmentUploadJob = null
        synchronized(pendingRecordingAttachmentLock) {
            pendingRecordingAttachmentIds.clear()
            pendingSharedTextPrefix = null
        }
        if (clearShared) {
            VoxLoopStateBus.clearSharedAttachments()
        }
        mainHandler.post {
            floatingBubble?.setScreenshotAttached(attached = VoxLoopStateBus.hasSharedAttachments())
        }
    }

    private fun runOnAudioExecutor(task: () -> Unit) {
        if (audioControlExecutor.isShutdown) return
        runCatching {
            audioControlExecutor.execute {
                try {
                    task()
                } catch (err: Exception) {
                    Log.e(TAG, "Audio control task failed", err)
                }
            }
        }
    }

    private fun submitOnAudioExecutor(task: () -> Unit): Future<*>? {
        if (audioControlExecutor.isShutdown) return null
        return runCatching {
            audioControlExecutor.submit {
                try {
                    task()
                } catch (err: Exception) {
                    Log.e(TAG, "Audio control submitted task failed", err)
                }
            }
        }.getOrNull()
    }

    private fun scheduleVadReopenSettleLocked(delayMs: Long) {
        if (delayMs <= 0L) return
        val targetAtMs = SystemClock.elapsedRealtime() + delayMs
        earliestVadReopenAtMs = max(earliestVadReopenAtMs, targetAtMs)
    }

    private fun awaitVadReopenSettleLocked() {
        val remainingMs = earliestVadReopenAtMs - SystemClock.elapsedRealtime()
        if (remainingMs <= 0L) return
        val deadlineMs = earliestVadReopenAtMs
        while (!serviceDestroyed &&
            !manualRecordingRequested.get() &&
            !webMicActive.get() &&
            prefs.alwaysListening &&
            !micForegroundBlocked
        ) {
            val leftMs = deadlineMs - SystemClock.elapsedRealtime()
            if (leftMs <= 0L) break
            try {
                Thread.sleep(leftMs.coerceAtMost(25L))
            } catch (_: InterruptedException) {
                break
            }
        }
    }

    private fun syncExternalMediaGate() {
        if (!::ttsPlayer.isInitialized || !::externalMediaDetector.isInitialized) return
        if (!prefs.pauseDuringMediaPlayback) {
            ttsPlayer.setExternalMediaPlaying(false, immediate = true)
            mainHandler.post { floatingBubble?.setMediaPausedIndicator(false) }
        } else {
            externalMediaDetector.refresh(forceNotify = true)
        }
    }

    private fun syncFloatingBubble() {
        mainHandler.post {
            if (serviceDestroyed) return@post
            val shouldShow = prefs.isConfigured() &&
                prefs.floatingBubbleEnabled &&
                Settings.canDrawOverlays(this)
            if (shouldShow) {
                val bubble = floatingBubble ?: FloatingPttBubble(
                    context = this,
                    prefs = prefs,
                    isManualRecordingActive = { manualRecordingRequested.get() },
                    onStartManualRecording = { startManualRecording() },
                    onStopManualRecordingAndSend = { stopManualRecordingAndSend() },
                    onCancelManualRecording = { cancelManualRecording() },
                    onCancelHandsFreeUtterance = { cancelHandsFreeUtterance() },
                    onStopTtsPlayback = { stopTtsPlayback(clearQueue = true) },
                    onCameraCaptureRequested = { onCameraCaptureRequested() },
                    hasPendingScreenshotAttachment = { hasAnyPendingScreenshotAttachment() },
                    onOpenPopoverUrl = { label, url -> openPopoverLinkOnMainThread(label, url) },
                    onSelectLiveTargetOverride = { peer -> selectLiveTargetOverride(peer) },
                    onClearPinnedTarget = { clearPinnedTarget() },
                ).also { floatingBubble = it }

                val attached = bubble.show()
                bubble.onPopoverPreferenceChanged(prefs.bubbleReplyPopoverEnabled)
                bubble.refreshAppearance()
                VoxLoopStateBus.update { it.copy(floatingBubbleVisible = attached) }
            } else {
                hideFloatingBubbleImmediate()
            }
            maybeUpdateNotification(force = true)
        }
    }

    private fun openPopoverLinkOnMainThread(label: String, url: String) {
        if (!UrlValidator.isSafeHttpUrl(url)) return
        val browserIntent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        if (VoxLoopStateBus.isAppInForeground) {
            runCatching { startActivity(browserIntent) }
            return
        }
        launchOpenUrlTrampoline(
            url = url,
            label = label,
            onFailure = {
                runCatching { startActivity(browserIntent) }
            },
        )
    }

    private fun hideFloatingBubbleImmediate() {
        floatingBubble?.hide()
        floatingBubble = null
        VoxLoopStateBus.update { it.copy(floatingBubbleVisible = false) }
    }

    private fun hasMicrophoneForegroundType(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        return runCatching {
            (foregroundServiceType and ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE) != 0
        }.getOrDefault(false)
    }

    private fun promoteToForeground(
        includeMicrophone: Boolean,
        trigger: String = "unspecified",
    ): Boolean = synchronized(foregroundPromoteLock) {
        val notification = buildLiveNotification(VoxLoopStateBus.state.value)
        val hasMicPerm = hasMicPermission()
        val action = ForegroundPromotionPolicy.decide(
            sdkInt = Build.VERSION.SDK_INT,
            includeMicrophone = includeMicrophone,
            hasMicPermission = hasMicPerm,
            hasStartedForeground = hasStartedForeground,
            alreadyHasMicrophoneType = hasMicrophoneForegroundType(),
        )

        when (action) {
            ForegroundPromotionAction.UPDATE_NOTIFICATION_ONLY -> {
                if (micForegroundBlocked) {
                    micForegroundBlocked = false
                    VoxLoopStateBus.update { st ->
                        st.copy(
                            micForegroundBlocked = false,
                            error = if (st.error == VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR) null else st.error,
                        )
                    }
                }
                runCatching { notificationManager.notify(LIVE_NOTIFICATION_ID, notification) }
                    .onFailure { Log.w(TAG, "Failed updating live foreground notification", it) }
                true
            }
            ForegroundPromotionAction.START_WITH_MICROPHONE -> {
                val fgType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                } else {
                    0
                }
                try {
                    ServiceCompat.startForeground(this, LIVE_NOTIFICATION_ID, notification, fgType)
                    hasStartedForeground = true
                    if (micForegroundBlocked) {
                        micForegroundBlocked = false
                        VoxLoopStateBus.update { st ->
                            st.copy(
                                micForegroundBlocked = false,
                                error = if (st.error == VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR) null else st.error,
                            )
                        }
                    }
                    true
                } catch (err: Exception) {
                    if (err is SecurityException || err is IllegalStateException) {
                        Log.w(TAG, "Microphone foreground type blocked; falling back to MEDIA_PLAYBACK", err)
                        micForegroundBlocked = true
                        emitDiagnosticAsync(
                            event = "fg_mic_blocked",
                            fields = mapOf(
                                "action" to trigger,
                                "error" to (err.message ?: err.javaClass.simpleName),
                            ),
                        )
                        VoxLoopStateBus.update { st ->
                            st.copy(
                                micForegroundBlocked = true,
                                vadPhase = VadPhase.IDLE,
                                micLevel = 0f,
                                error = VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR,
                            )
                        }
                        val blockedNotification = buildLiveNotification(VoxLoopStateBus.state.value)
                        val fallbackType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                        } else {
                            0
                        }
                        runCatching {
                            ServiceCompat.startForeground(
                                this,
                                LIVE_NOTIFICATION_ID,
                                blockedNotification,
                                fallbackType,
                            )
                            hasStartedForeground = true
                        }.onFailure { fallbackErr ->
                            Log.w(TAG, "Fallback MEDIA_PLAYBACK startForeground also blocked", fallbackErr)
                        }
                        false
                    } else {
                        throw err
                    }
                }
            }
            ForegroundPromotionAction.START_MEDIA_PLAYBACK_ONLY -> {
                val fgType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                } else {
                    0
                }
                val promoted = runCatching {
                    ServiceCompat.startForeground(this, LIVE_NOTIFICATION_ID, notification, fgType)
                    hasStartedForeground = true
                    true
                }.onFailure { err ->
                    Log.w(TAG, "MEDIA_PLAYBACK startForeground blocked ($trigger)", err)
                }.getOrDefault(false)
                if (promoted && micForegroundBlocked) {
                    micForegroundBlocked = false
                    VoxLoopStateBus.update { st ->
                        st.copy(
                            micForegroundBlocked = false,
                            error = if (st.error == VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR) null else st.error,
                        )
                    }
                }
                !includeMicrophone
            }
        }
    }

    private fun armWebMicWatchdog() {
        synchronized(webMicWatchdogLock) {
            webMicTimeoutJob?.cancel()
            webMicTimeoutJob = scope.launch {
                delay(WEB_MIC_AUTO_RELEASE_MS)
                if (isActive && webMicActive.get()) {
                    Log.w(
                        TAG,
                        "WebView mic active timed out after ${WEB_MIC_AUTO_RELEASE_MS}ms; auto-releasing",
                    )
                    updateWebMicActiveState(active = false, resumeVadIfNeeded = true)
                }
            }
        }
    }

    private fun cancelWebMicWatchdog() {
        synchronized(webMicWatchdogLock) {
            webMicTimeoutJob?.cancel()
            webMicTimeoutJob = null
        }
    }

    private fun updateWebMicActiveState(
        active: Boolean,
        awaitCompletionMs: Long = 0L,
        resumeVadIfNeeded: Boolean = false,
    ) {
        val future = submitOnAudioExecutor {
            updateWebMicActiveStateLocked(active = active, resumeVadIfNeeded = resumeVadIfNeeded)
        }
        if (awaitCompletionMs > 0L && future != null) {
            runCatching { future.get(awaitCompletionMs, TimeUnit.MILLISECONDS) }
                .onFailure { err ->
                    Log.w(TAG, "Timed out awaiting web mic transition (active=$active)", err)
                }
        }
    }

    private fun updateWebMicActiveStateLocked(
        active: Boolean,
        resumeVadIfNeeded: Boolean,
    ) {
        if (serviceDestroyed) return
        if (active) {
            val wasActive = webMicActive.getAndSet(true)
            emitDiagnosticAsync(
                event = "web_mic_changed",
                fields = mapOf(
                    "active" to true,
                    "wasActive" to wasActive,
                    "alwaysListening" to prefs.alwaysListening,
                ),
            )
            synchronized(userSpeakingLock) {
                syncUserSpeakingGateLocked()
            }
            stopListeningLocked("web_mic_active")
            VoxLoopStateBus.update {
                it.copy(
                    webMicActive = true,
                    vadPhase = if (manualRecordingRequested.get()) it.vadPhase else VadPhase.IDLE,
                    micLevel = if (manualRecordingRequested.get()) it.micLevel else 0f,
                )
            }
            armWebMicWatchdog()
            maybeUpdateNotification(force = true)
        } else {
            val wasActive = webMicActive.getAndSet(false)
            emitDiagnosticAsync(
                event = "web_mic_changed",
                fields = mapOf(
                    "active" to false,
                    "wasActive" to wasActive,
                    "alwaysListening" to prefs.alwaysListening,
                ),
            )
            cancelWebMicWatchdog()
            val becameIdle = synchronized(userSpeakingLock) {
                syncUserSpeakingGateLocked()
                wasActive && !isRecordingOrRoutingActiveLocked()
            }
            VoxLoopStateBus.update { it.copy(webMicActive = false) }
            if (becameIdle) {
                sweepSupersededHeardNotifies()
            }
            if (wasActive) {
                scheduleVadReopenSettleLocked(WEB_MIC_RELEASE_SETTLE_MS)
            }
            if (resumeVadIfNeeded &&
                prefs.isConfigured() &&
                prefs.alwaysListening &&
                hasMicPermission() &&
                !micForegroundBlocked
            ) {
                if (promoteToForeground(includeMicrophone = true, trigger = "web_mic_resume")) {
                    syncVadRecorderLocked(wantMic = true, fromRecovery = false)
                }
            }
            maybeUpdateNotification(force = true)
        }
    }

    private fun syncBargeInConfig(modeOverride: String? = null) {
        if (serviceDestroyed || !::vadRecorder.isInitialized || !::prefs.isInitialized) return
        val mode = VoxLoopPrefs.normalizeBargeInMode(modeOverride ?: prefs.bargeInMode)
        val headsetConnected = if (::isolatedOutputDetector.isInitialized) {
            isolatedOutputDetector.isHeadsetConnected
        } else {
            false
        }
        val config = BargeInPolicy.resolve(mode = mode, isHeadsetConnected = headsetConnected)
        vadRecorder.setBargeInConfig(active = config.active, strictSpeaker = config.strictSpeaker)
        val sig = "$mode|$headsetConnected|${config.active}|${config.strictSpeaker}"
        if (sig != lastBargeInSignature) {
            lastBargeInSignature = sig
            Log.d(
                TAG,
                "Barge-in config updated: mode=$mode headset=$headsetConnected active=${config.active} strictSpeaker=${config.strictSpeaker}",
            )
            emitDiagnosticAsync(
                event = "barge_in_config_updated",
                fields = mapOf(
                    "mode" to mode,
                    "headsetConnected" to headsetConnected,
                    "bargeInActive" to config.active,
                    "strictSpeaker" to config.strictSpeaker,
                ),
            )
        }
    }

    private fun syncVadRecorder(wantMic: Boolean, fromRecovery: Boolean = false) {
        runOnAudioExecutor {
            syncVadRecorderLocked(wantMic = wantMic, fromRecovery = fromRecovery)
        }
    }

    private fun syncVadRecorderLocked(wantMic: Boolean, fromRecovery: Boolean = false) {
        if (serviceDestroyed) return
        if (wantMic) {
            if (manualRecordingRequested.get()) {
                // VAD will resume automatically as soon as manual PTT capture finishes.
                return
            }
            if (webMicActive.get()) {
                // VAD is intentionally paused while WebView holds getUserMedia.
                stopListeningLocked("web_mic_active")
                return
            }
            if (micForegroundBlocked) {
                stopListeningLocked("mic_foreground_blocked")
                return
            }
            if (!hasMicPermission()) {
                prefs.alwaysListening = false
                syncVadHeartbeat()
                VoxLoopStateBus.update {
                    it.copy(
                        alwaysListening = false,
                        vadPhase = VadPhase.IDLE,
                        micLevel = 0f,
                        error = "Microphone permission required.",
                    )
                }
                stopListeningLocked("missing_mic_permission")
                return
            }
            if (!fromRecovery) {
                cancelVadRecovery(resetBackoff = true)
            }
            val silenceTimeoutMs = prefs.silenceTimeoutMs
            val sensitivity = prefs.vadSensitivity
            vadRecorder.configure(silenceTimeoutMs, sensitivity)
            if (!vadRecorder.isRunning()) {
                awaitVadReopenSettleLocked()
                if (serviceDestroyed ||
                    manualRecordingRequested.get() ||
                    webMicActive.get() ||
                    micForegroundBlocked ||
                    !prefs.alwaysListening ||
                    !hasMicPermission() ||
                    vadRecorder.isRunning()
                ) {
                    return
                }
                if (!promoteToForeground(
                        includeMicrophone = true,
                        trigger = if (fromRecovery) "vad_recovery" else "sync_vad",
                    )
                ) {
                    stopListeningLocked("fg_promote_failed")
                    return
                }
                val started = vadRecorder.start(silenceTimeoutMs, sensitivity)
                if (!started) {
                    if (!hasMicPermission()) {
                        prefs.alwaysListening = false
                        syncVadHeartbeat()
                        VoxLoopStateBus.update { it.copy(alwaysListening = false) }
                    } else if (prefs.alwaysListening && !micForegroundBlocked) {
                        scheduleVadRecovery(ContinuousVadRecorder.INTERRUPTED_REASON)
                    }
                } else {
                    val snap = vadRecorder.snapshotTelemetry(resetWindow = false)
                    emitDiagnosticAsync(
                        event = "vad_started",
                        fields = mapOf(
                            "audioSource" to snap.audioSourceUsed,
                            "audioSessionId" to snap.audioSessionId,
                            "silenceTimeoutMs" to silenceTimeoutMs,
                            "sensitivity" to sensitivity.name,
                        ),
                    )
                    VoxLoopStateBus.update { st ->
                        if (st.error?.startsWith("Microphone ") == true) {
                            st.copy(error = null)
                        } else {
                            st
                        }
                    }
                    maybeUpdateNotification(force = true)
                }
            }
        } else {
            stopListeningLocked("listening_disabled")
        }
    }

    private fun stopListeningInternal(reason: String = "listening_disabled") {
        runOnAudioExecutor {
            stopListeningLocked(reason)
        }
    }

    private fun stopListeningLocked(reason: String = "listening_disabled") {
        cancelVadRecovery(resetBackoff = true)
        val wasRunning = vadRecorder.isRunning()
        vadRecorder.stop()
        if (wasRunning) {
            emitDiagnosticAsync(
                event = "vad_stopped",
                fields = mapOf("reason" to reason),
            )
        }
        if (!manualRecordingRequested.get()) {
            VoxLoopStateBus.update { it.copy(vadPhase = VadPhase.IDLE, micLevel = 0f) }
        }
        updateVadSpeaking(false)
    }

    private fun cancelVadRecovery(resetBackoff: Boolean) {
        synchronized(vadRecoveryLock) {
            vadRecoveryJob?.cancel()
            vadRecoveryJob = null
            if (resetBackoff) {
                vadRecoveryAttempt = 0
            }
        }
    }

    private fun scheduleVadRecovery(reason: String) {
        activeRecordingStartedElapsedMs = 0L
        updateVadSpeaking(false)
        if (serviceDestroyed ||
            !prefs.alwaysListening ||
            !hasMicPermission() ||
            manualRecordingRequested.get() ||
            webMicActive.get() ||
            micForegroundBlocked
        ) {
            cancelVadRecovery(resetBackoff = true)
            maybeUpdateNotification(force = true)
            return
        }
        VoxLoopStateBus.update { it.copy(error = reason, vadPhase = VadPhase.IDLE, micLevel = 0f) }
        maybeUpdateNotification(force = true)

        synchronized(vadRecoveryLock) {
            val attempt = vadRecoveryAttempt
            val delayMs = VAD_RECOVERY_BACKOFF_MS[attempt.coerceAtMost(VAD_RECOVERY_BACKOFF_MS.lastIndex)]
            vadRecoveryAttempt = (attempt + 1).coerceAtMost(VAD_RECOVERY_BACKOFF_MS.lastIndex)
            vadRecoveryJob?.cancel()
            vadRecoveryJob = scope.launch {
                delay(delayMs)
                if (!isActive || serviceDestroyed) return@launch
                runOnAudioExecutor {
                    if (serviceDestroyed ||
                        !prefs.alwaysListening ||
                        !hasMicPermission() ||
                        manualRecordingRequested.get() ||
                        webMicActive.get() ||
                        micForegroundBlocked ||
                        vadRecorder.isRunning()
                    ) {
                        return@runOnAudioExecutor
                    }
                    Log.i(TAG, "Self-healing VAD restart (attempt=${attempt + 1}, delayMs=$delayMs)")
                    if (promoteToForeground(includeMicrophone = true, trigger = "vad_recovery")) {
                        syncVadRecorderLocked(wantMic = true, fromRecovery = true)
                    }
                }
            }
        }
    }

    private fun updateVadSpeaking(speaking: Boolean) {
        val becameIdle = synchronized(userSpeakingLock) {
            val wasSpeaking = vadSpeaking
            vadSpeaking = speaking
            syncUserSpeakingGateLocked()
            wasSpeaking && !speaking && !isRecordingOrRoutingActiveLocked()
        }
        if (becameIdle) {
            sweepSupersededHeardNotifies()
        }
    }

    private fun updateManualRecording(recording: Boolean) {
        val becameIdle = synchronized(userSpeakingLock) {
            manualRecording = recording
            syncUserSpeakingGateLocked()
            !recording && !isRecordingOrRoutingActiveLocked()
        }
        if (becameIdle) {
            sweepSupersededHeardNotifies()
        }
    }

    private fun beginTranscription() {
        synchronized(userSpeakingLock) {
            activeTranscriptions += 1
            syncUserSpeakingGateLocked()
        }
    }

    private fun endTranscription() {
        val becameIdle = synchronized(userSpeakingLock) {
            val wasActive = activeTranscriptions > 0
            activeTranscriptions = (activeTranscriptions - 1).coerceAtLeast(0)
            syncUserSpeakingGateLocked()
            wasActive && !isRecordingOrRoutingActiveLocked()
        }
        if (becameIdle) {
            sweepSupersededHeardNotifies()
        }
    }

    private fun hasActiveTranscriptions(): Boolean {
        return synchronized(userSpeakingLock) { activeTranscriptions > 0 }
    }

    private fun syncUserSpeakingGateLocked() {
        if (::ttsPlayer.isInitialized) {
            ttsPlayer.setUserSpeaking(
                vadSpeaking || manualRecording || activeTranscriptions > 0 || webMicActive.get(),
            )
        }
    }

    private fun isRecordingOrRoutingActive(): Boolean {
        return synchronized(userSpeakingLock) {
            isRecordingOrRoutingActiveLocked()
        }
    }

    private fun isRecordingOrRoutingActiveLocked(): Boolean {
        return manualRecordingRequested.get() ||
            webMicActive.get() ||
            vadSpeaking ||
            manualRecording ||
            activeTranscriptions > 0
    }

    private fun handlePlaybackFinishedForAutoAck(messageId: String, cancelled: Boolean) {
        if (cancelled || messageId.isBlank()) return
        notifyAutoAckTracker.recordHeard(messageId, cancelled = false)
        sweepSupersededHeardNotifies()
    }

    private fun sweepSupersededHeardNotifies(
        isActiveSpeaker: Boolean = VoxLoopStateBus.state.value.isActiveSpeaker,
    ) {
        if (serviceDestroyed || !::notifyAutoAckTracker.isInitialized || !::ttsPlayer.isInitialized) {
            return
        }
        val toDismiss = notifyAutoAckTracker.drainSupersededHeardNotifies(
            waitingMessages = waitingMessages.values,
            isActiveSpeaker = isActiveSpeaker,
            isRecordingActive = isRecordingOrRoutingActive(),
            isMessageActiveOrQueued = { ttsPlayer.isMessageActiveOrQueued(it) },
        )
        for (oldId in toDismiss) {
            autoDismissHeardNotify(oldId)
        }
    }

    private fun autoDismissHeardNotify(messageId: String) {
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) {
            notifyAutoAckTracker.onDismissFailed(messageId)
            return
        }
        val token = prefs.token
        Log.d(TAG, "Auto-dismissing heard superseded notify id=$messageId")
        scope.launch {
            runCatching {
                apiClient.dismissMessage(serverUrl, token, messageId)
            }.onSuccess {
                waitingMessages.remove(messageId)
                removePendingPopover(messageId)
                notifyAutoAckTracker.forget(messageId)
            }.onFailure { err ->
                Log.w(TAG, "Failed to auto-dismiss heard notify id=$messageId", err)
                notifyAutoAckTracker.onDismissFailed(messageId)
            }
        }
    }

    private fun connectEventStream() {
        closeEventStream()
        if (serviceDestroyed) return
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) return

        val token = prefs.token
        val deviceId = prefs.deviceId
        lastStreamActivityAt.set(SystemClock.elapsedRealtime())

        val es = apiClient.openEventStream(
            serverUrl = serverUrl,
            token = token,
            deviceId = deviceId,
            listener = object : EventSourceListener() {
                override fun onOpen(eventSource: EventSource, response: Response) {
                    if (activeEventSource.get() !== eventSource) return
                    lastStreamActivityAt.set(SystemClock.elapsedRealtime())
                    reconnectAttempt = 0
                    VoxLoopStateBus.update { it.copy(connected = true, error = null) }
                    maybeUpdateNotification(force = true)

                    scope.launch {
                        flushPendingCrashReportIfNeeded()
                        refreshCachedSessionsAsync(force = true)
                        runCatching {
                            apiClient.registerDevice(
                                serverUrl = serverUrl,
                                token = token,
                                deviceId = deviceId,
                                label = prefs.deviceLabel,
                                appVersion = BuildConfig.VERSION_NAME,
                                versionCode = BuildConfig.VERSION_CODE,
                            )
                        }
                        if (ActiveSpeakerPolicy.shouldAutoClaimOnConnect(
                                autoPlayAudio = prefs.autoPlayAudio,
                                isAppInForeground = VoxLoopStateBus.isAppInForeground,
                            )
                        ) {
                            runCatching {
                                apiClient.claimActiveSpeaker(
                                    serverUrl,
                                    token,
                                    deviceId,
                                    prefs.deviceLabel,
                                )
                            }.onFailure { err ->
                                Log.w(TAG, "Failed to claim active speaker on SSE open", err)
                            }
                        }
                    }
                    startWatchdog(eventSource)
                }

                override fun onEvent(
                    eventSource: EventSource,
                    id: String?,
                    type: String?,
                    data: String,
                ) {
                    if (activeEventSource.get() !== eventSource) return
                    lastStreamActivityAt.set(SystemClock.elapsedRealtime())
                    if (type == "ping" || data.isBlank() || data == "{}") return
                    handleStreamEventJson(data)
                }

                override fun onClosed(eventSource: EventSource) {
                    if (activeEventSource.get() !== eventSource) return
                    scheduleReconnect("Stream closed")
                }

                override fun onFailure(
                    eventSource: EventSource,
                    t: Throwable?,
                    response: Response?,
                ) {
                    if (activeEventSource.get() !== eventSource) return
                    val msg = when {
                        response != null -> "SSE HTTP ${response.code}"
                        t != null -> t.message ?: "Connection lost"
                        else -> "Connection lost"
                    }
                    Log.w(TAG, "SSE failure: $msg")
                    scheduleReconnect(msg)
                }
            },
        )
        activeEventSource.set(es)
        if (serviceDestroyed) {
            closeEventStream()
        }
    }

    private fun startWatchdog(expectedSource: EventSource) {
        watchdogJob?.cancel()
        watchdogJob = scope.launch {
            while (isActive && activeEventSource.get() === expectedSource) {
                delay(15_000L)
                val idleMs = SystemClock.elapsedRealtime() - lastStreamActivityAt.get()
                if (idleMs > STREAM_WATCHDOG_TIMEOUT_MS && activeEventSource.get() === expectedSource) {
                    Log.w(TAG, "SSE watchdog timeout after ${idleMs}ms; reconnecting")
                    scheduleReconnect("Connection timed out")
                    break
                }
            }
        }
    }

    private fun scheduleReconnect(reason: String) {
        closeEventStream()
        if (serviceDestroyed) return
        VoxLoopStateBus.update { it.copy(connected = false, error = reason) }
        maybeUpdateNotification(force = true)

        val attempt = reconnectAttempt.coerceAtMost(4)
        reconnectAttempt += 1
        val delayMs = min(15_000L, 1_000L shl attempt)

        reconnectJob?.cancel()
        reconnectJob = scope.launch {
            delay(delayMs)
            if (isActive && !serviceDestroyed && prefs.isConfigured()) {
                connectEventStream()
            }
        }
    }

    private fun closeEventStream() {
        watchdogJob?.cancel()
        watchdogJob = null
        reconnectJob?.cancel()
        reconnectJob = null
        val prev = activeEventSource.getAndSet(null)
        VoxLoopApiClient.cancelEventSourceAsync(prev)
    }

    private fun handleStreamEventJson(rawJson: String) {
        val json = try {
            JSONObject(rawJson)
        } catch (_: Exception) {
            return
        }

        when (optNonNullString(json, "type")) {
            "queue_snapshot" -> handleQueueSnapshot(json)
            "message_created" -> handleMessageCreated(json)
            "message_audio_ready" -> handleMessageAudioReady(json)
            "message_replied" -> handleMessageReplied(json)
            "message_dismissed" -> {
                val msgId = optNonNullString(json, "id")
                if (msgId.isNotEmpty()) {
                    waitingMessages.remove(msgId)
                    notifyAutoAckTracker.forget(msgId)
                    removePendingPopover(msgId)
                    ttsPlayer.cancelMessage(msgId)
                    mainHandler.post { floatingBubble?.dismissReplyPopover(msgId) }
                }
                val unread = json.optInt("unread_count", waitingMessages.size)
                VoxLoopStateBus.update { it.copy(unreadCount = unread) }
            }
            "speaker_changed" -> {
                val activeId = optNonNullString(json, "active_speaker_device_id")
                lastKnownActiveSpeakerId = activeId
                val isActive = activeId == prefs.deviceId
                VoxLoopStateBus.update {
                    it.copy(isActiveSpeaker = isActive)
                }
                if (!isActive) {
                    clearPendingPopovers()
                    ttsPlayer.clearAll()
                    mainHandler.post { floatingBubble?.dismissReplyPopover(messageId = null) }
                } else {
                    sweepSupersededHeardNotifies(isActiveSpeaker = true)
                }
            }
            "dnd_changed" -> {
                if (optNonNullString(json, "device_id") == prefs.deviceId) {
                    val enabled = json.optBoolean("enabled", false)
                    VoxLoopStateBus.update { it.copy(dndEnabled = enabled) }
                }
            }
            "dispatch_sent" -> handleDispatchSent(json)
            "open_url" -> handleOpenUrlEvent(json)
        }
    }

    private fun handleMessageReplied(json: JSONObject) {
        val msgObj = json.optJSONObject("message")
        val msgId = if (msgObj != null) optNonNullString(msgObj, "id") else ""
        val tracked = if (msgId.isNotEmpty()) waitingMessages.remove(msgId) else null
        if (msgId.isNotEmpty()) {
            notifyAutoAckTracker.forget(msgId)
            removePendingPopover(msgId)
            ttsPlayer.cancelMessage(msgId)
            mainHandler.post { floatingBubble?.dismissReplyPopover(msgId) }
        }
        val peer = tracked?.agentPeer?.takeIf { it.isNotBlank() }
            ?: msgObj?.let { optNonNullString(it, "agent_peer") }.orEmpty()
        if (peer.isNotEmpty()) {
            val repliedAtMs = msgObj?.let { parseIsoMillis(optNonNullString(it, "replied_at")) }
                ?: System.currentTimeMillis()
            recordSessionInteraction(peer, repliedAtMs)
            val nowMs = SystemClock.elapsedRealtime()
            val session = cachedSessions.firstOrNull { it.peer == peer }
            val source = msgObj?.let { optNonNullString(it, "source").ifEmpty { null } }
                ?: session?.source
            val sessionLabel = session?.let(::resolveSessionDisplayLabel)
            val label = msgObj?.let {
                optNonNullString(it, "sender_nickname")
                    .ifEmpty { optNonNullString(it, "session_title") }
            }?.takeIf { it.isNotEmpty() }
                ?: tracked?.displayLabel?.takeIf { it.isNotBlank() }
                ?: sessionLabel
                ?: peer
            updateStickyTarget(
                peer = peer,
                source = source,
                label = label,
                nowMs = nowMs,
            )
        }
        val unread = json.optInt("unread_count", waitingMessages.size)
        VoxLoopStateBus.update { it.copy(unreadCount = unread) }
    }

    private fun handleDispatchSent(json: JSONObject) {
        val dispatch = json.optJSONObject("dispatch") ?: return
        val peer = optNonNullString(dispatch, "peer")
        if (peer.isEmpty()) return
        recordSessionInteraction(peer, parseIsoMillis(optNonNullString(dispatch, "created_at")))
        val nowMs = SystemClock.elapsedRealtime()
        val session = cachedSessions.firstOrNull { it.peer == peer }
        val source = optNonNullString(dispatch, "source").ifEmpty { null } ?: session?.source
        val existingLabel = stickyRouter.activeTarget(nowMs)
            ?.takeIf { it.peer == peer }
            ?.label
        val sessionLabel = session?.let(::resolveSessionDisplayLabel)
        val label = sessionLabel
            ?: optNonNullString(dispatch, "title")
                .ifEmpty { existingLabel.orEmpty() }
                .ifEmpty { optNonNullString(dispatch, "project") }
                .ifEmpty { peer }
        updateStickyTarget(
            peer = peer,
            source = source,
            label = label,
            nowMs = nowMs,
        )
        refreshCachedSessionsAsync(force = false)
    }

    private fun resolveSessionDisplayLabel(session: CachedSessionInfo): String? {
        return session.nickname?.trim()?.takeIf { it.isNotEmpty() }
            ?: session.title?.trim()?.takeIf { it.isNotEmpty() }
            ?: session.project?.trim()?.takeIf { it.isNotEmpty() }
    }

    private fun resolveMessageDisplayLabel(msg: JSONObject): String? {
        val peer = optNonNullString(msg, "agent_peer")
        val sessionLabel = peer.takeIf { it.isNotEmpty() }?.let { targetPeer ->
            cachedSessions.firstOrNull { it.peer == targetPeer }?.let(::resolveSessionDisplayLabel)
        }
        return optNonNullString(msg, "sender_nickname").ifEmpty { null }
            ?: optNonNullString(msg, "session_title").ifEmpty { null }
            ?: sessionLabel
            ?: optNonNullString(msg, "project").ifEmpty { null }
            ?: peer.ifEmpty { null }
    }

    private fun rememberMessageAgentLabel(messageId: String, label: String?) {
        val id = messageId.trim()
        val cleanLabel = label?.trim()
        if (id.isEmpty() || cleanLabel.isNullOrEmpty()) return
        synchronized(messageAgentLabelsLock) {
            messageAgentLabels.remove(id)
            messageAgentLabels[id] = cleanLabel
            while (messageAgentLabels.size > MAX_MESSAGE_AGENT_LABELS) {
                val oldestKey = messageAgentLabels.entries.iterator().next().key
                messageAgentLabels.remove(oldestKey)
            }
        }
    }

    private fun clearMessageAgentLabels() {
        synchronized(messageAgentLabelsLock) {
            messageAgentLabels.clear()
        }
    }

    private fun resolvePlayingAgentLabel(messageId: String?): String? {
        val id = messageId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val tracked = waitingMessages[id]
        if (tracked != null) {
            val sessionLabel = tracked.agentPeer.takeIf { it.isNotBlank() }?.let { peer ->
                cachedSessions.firstOrNull { it.peer == peer }?.let(::resolveSessionDisplayLabel)
            }
            val fromTracked = tracked.displayLabel.trim().takeIf { it.isNotEmpty() && it != tracked.agentPeer }
                ?: sessionLabel
                ?: tracked.displayLabel.trim().takeIf { it.isNotEmpty() }
                ?: tracked.agentPeer.trim().takeIf { it.isNotEmpty() }
            if (fromTracked != null) {
                rememberMessageAgentLabel(id, fromTracked)
                return fromTracked
            }
        }
        val cached = synchronized(messageAgentLabelsLock) {
            messageAgentLabels[id]
        }
        if (!cached.isNullOrBlank()) {
            val upgraded = cachedSessions.firstOrNull { it.peer == cached }?.let(::resolveSessionDisplayLabel)
            return upgraded ?: cached
        }
        return null
    }

    private fun handleQueueSnapshot(json: JSONObject) {
        refreshCachedSessionsAsync(force = true)
        val previousReceivedAt = waitingMessages.mapValues { it.value.receivedAtElapsedMs }
        val snapshotElapsedMs = SystemClock.elapsedRealtime()
        waitingMessages.clear()
        val messages = json.optJSONArray("messages") ?: JSONArray()
        for (i in 0 until messages.length()) {
            val msg = messages.optJSONObject(i) ?: continue
            val id = optNonNullString(msg, "id")
            if (id.isNotEmpty()) {
                rememberMessageAgentLabel(id, resolveMessageDisplayLabel(msg))
            }
            val msgPeer = optNonNullString(msg, "agent_peer")
            if (msgPeer.isNotEmpty()) {
                recordSessionInteraction(msgPeer, parseOptionalIsoMillis(optNonNullString(msg, "created_at")))
                recordSessionInteraction(msgPeer, parseOptionalIsoMillis(optNonNullString(msg, "replied_at")))
            }
            if (optNonNullString(msg, "status") == "waiting") {
                trackWaitingMessage(
                    msg = msg,
                    receivedAtElapsedMs = previousReceivedAt[id] ?: snapshotElapsedMs,
                )
            }
        }
        val dispatches = json.optJSONArray("dispatches")
        if (dispatches != null) {
            for (i in 0 until dispatches.length()) {
                val dispatch = dispatches.optJSONObject(i) ?: continue
                val dispatchPeer = optNonNullString(dispatch, "peer")
                if (dispatchPeer.isNotEmpty()) {
                    recordSessionInteraction(dispatchPeer, parseOptionalIsoMillis(optNonNullString(dispatch, "created_at")))
                    recordSessionInteraction(dispatchPeer, parseOptionalIsoMillis(optNonNullString(dispatch, "delivered_at")))
                }
            }
        }
        val activeSpeakerId = optNonNullString(json, "active_speaker_device_id")
        lastKnownActiveSpeakerId = activeSpeakerId
        val isActive = activeSpeakerId == prefs.deviceId
        var dnd = false
        val devices = json.optJSONArray("devices")
        if (devices != null) {
            for (i in 0 until devices.length()) {
                val d = devices.optJSONObject(i) ?: continue
                if (optNonNullString(d, "device_id") == prefs.deviceId) {
                    dnd = d.optBoolean("dnd_enabled", false)
                    break
                }
            }
        }
        val unread = json.optInt("unread_count", waitingMessages.size)
        VoxLoopStateBus.update {
            it.copy(
                isActiveSpeaker = isActive,
                dndEnabled = dnd,
                unreadCount = unread,
            )
        }
        if (!isActive) {
            clearPendingPopovers()
            ttsPlayer.clearAll()
            mainHandler.post { floatingBubble?.dismissReplyPopover(messageId = null) }
            if (ActiveSpeakerPolicy.shouldAutoClaimOnEmptySnapshot(prefs.autoPlayAudio, activeSpeakerId)) {
                claimActiveSpeakerAsync("empty queue snapshot")
            }
        }
        notifyAutoAckTracker.onQueueSnapshot(
            waitingMessages = waitingMessages.values,
            isActiveSpeaker = isActive,
            isMessageActiveOrQueued = { ttsPlayer.isMessageActiveOrQueued(it) },
        )
        sweepSupersededHeardNotifies(isActiveSpeaker = isActive)
    }

    private fun claimActiveSpeakerAsync(reason: String) {
        val serverUrl = prefs.serverUrl
        val token = prefs.token
        val deviceId = prefs.deviceId
        val label = prefs.deviceLabel
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) return
        scope.launch {
            runCatching {
                apiClient.claimActiveSpeaker(serverUrl, token, deviceId, label)
            }.onFailure { err ->
                Log.w(TAG, "Failed to claim active speaker ($reason)", err)
            }
        }
    }

    private fun handleMessageCreated(json: JSONObject) {
        val msg = json.optJSONObject("message") ?: return
        val id = optNonNullString(msg, "id")
        if (id.isEmpty()) return
        val resolvedDisplayLabel = resolveMessageDisplayLabel(msg)
        rememberMessageAgentLabel(id, resolvedDisplayLabel)
        val agentPeer = optNonNullString(msg, "agent_peer")
        if (agentPeer.isNotEmpty()) {
            recordSessionInteraction(agentPeer, parseIsoMillis(optNonNullString(msg, "created_at")))
        }

        val status = optNonNullString(msg, "status")
        val tracked = if (status == "waiting") {
            trackWaitingMessage(msg, receivedAtElapsedMs = SystemClock.elapsedRealtime())
        } else {
            null
        }
        if (tracked != null) {
            notifyAutoAckTracker.observeMessage(tracked.id, tracked.createdAtMs)
        }
        val unread = json.optInt("unread_count", waitingMessages.size)
        VoxLoopStateBus.update { it.copy(unreadCount = unread) }

        val state = VoxLoopStateBus.state.value
        val shouldPlay = ActiveSpeakerPolicy.shouldPlayIncomingAudio(
            autoPlayAudio = prefs.autoPlayAudio,
            dndEnabled = state.dndEnabled,
            isActiveSpeaker = state.isActiveSpeaker,
        )
        val shouldShowPopover = ActiveSpeakerPolicy.shouldShowReplyPopover(
            dndEnabled = state.dndEnabled,
            isActiveSpeaker = state.isActiveSpeaker,
        )
        if (status == "waiting") {
            val spokenText = optNonNullString(msg, "spoken_text")
            if (shouldShowPopover &&
                spokenText.isNotEmpty() &&
                prefs.floatingBubbleEnabled &&
                prefs.bubbleReplyPopoverEnabled &&
                state.floatingBubbleVisible
            ) {
                val senderLabel = resolvedDisplayLabel ?: "Agent"
                val links = parseMessageLinks(msg.optJSONArray("links"))
                val pausedForMedia = shouldPlay &&
                    prefs.pauseDuringMediaPlayback &&
                    ::externalMediaDetector.isInitialized &&
                    externalMediaDetector.isExternalMediaPlaying
                val popoverMsg = BubblePopoverMessage(
                    messageId = id,
                    senderLabel = senderLabel,
                    spokenText = spokenText,
                    links = links,
                    pausedForMedia = pausedForMedia,
                )
                val deferUntilPlayback = shouldPlay &&
                    (ttsPlayer.hasActiveOrQueuedItems() || manualRecordingRequested.get() || webMicActive.get())
                if (deferUntilPlayback) {
                    rememberPendingPopover(popoverMsg)
                } else {
                    mainHandler.post {
                        floatingBubble?.showReplyPopover(popoverMsg, expectAudio = shouldPlay)
                    }
                }
            }
        }

        if (shouldPlay && status == "waiting") {
            val introUrl = optNonNullString(msg, "intro_audio_url").ifEmpty { null }
            val bodyUrl = optNonNullString(msg, "audio_url").ifEmpty { null }
            Log.d(
                TAG,
                "message_created id=$id status=$status intro=${introUrl != null} body=${bodyUrl != null}",
            )
            ttsPlayer.enqueueMessage(id, introUrl, bodyUrl)
        } else {
            Log.d(
                TAG,
                "message_created skipped TTS id=$id status=$status autoPlay=${prefs.autoPlayAudio} dnd=${state.dndEnabled} activeSpeaker=${state.isActiveSpeaker}",
            )
        }

        if (tracked != null) {
            sweepSupersededHeardNotifies(isActiveSpeaker = state.isActiveSpeaker)
            refreshCachedSessionsAsync(force = false)
        }
    }

    private fun parseMessageLinks(array: JSONArray?): List<BubblePopoverLink> {
        if (array == null || array.length() == 0) return emptyList()
        val result = ArrayList<BubblePopoverLink>(array.length())
        for (i in 0 until array.length()) {
            val item = array.optJSONObject(i) ?: continue
            val url = optNonNullString(item, "url")
            if (!UrlValidator.isSafeHttpUrl(url)) continue
            val label = optNonNullString(item, "label").ifEmpty { url }
            result.add(BubblePopoverLink(label = label, url = url))
        }
        return result
    }

    private fun handleMessageAudioReady(json: JSONObject) {
        val id = optNonNullString(json, "id")
        if (id.isEmpty()) return
        val audioUrl = optNonNullString(json, "audio_url").ifEmpty { null }
        val error = optNonNullString(json, "error").ifEmpty { null }
        val state = VoxLoopStateBus.state.value
        if (ActiveSpeakerPolicy.shouldPlayIncomingAudio(
                autoPlayAudio = prefs.autoPlayAudio,
                dndEnabled = state.dndEnabled,
                isActiveSpeaker = state.isActiveSpeaker,
            )
        ) {
            Log.d(
                TAG,
                "message_audio_ready id=$id hasUrl=${audioUrl != null} hasError=${error != null}",
            )
            ttsPlayer.onMessageAudioReady(id, audioUrl, error)
        } else {
            Log.d(
                TAG,
                "message_audio_ready skipped TTS id=$id autoPlay=${prefs.autoPlayAudio} dnd=${state.dndEnabled} activeSpeaker=${state.isActiveSpeaker}",
            )
        }
    }

    private fun trackWaitingMessage(
        msg: JSONObject,
        receivedAtElapsedMs: Long,
    ): TrackedWaitingMessage? {
        val id = optNonNullString(msg, "id")
        if (id.isEmpty()) return null
        val mode = optNonNullString(msg, "mode").ifEmpty { "notify" }
        val peer = optNonNullString(msg, "agent_peer")
        val displayLabel = resolveMessageDisplayLabel(msg).orEmpty()
        rememberMessageAgentLabel(id, displayLabel)
        val createdAtMs = parseIsoMillis(optNonNullString(msg, "created_at"))
        val tracked = TrackedWaitingMessage(
            id = id,
            mode = mode,
            agentPeer = peer,
            displayLabel = displayLabel,
            createdAtMs = createdAtMs,
            receivedAtElapsedMs = receivedAtElapsedMs,
        )
        waitingMessages[id] = tracked
        return tracked
    }

    private fun optNonNullString(obj: JSONObject, key: String): String {
        return if (obj.isNull(key)) "" else obj.optString(key, "").trim()
    }

    private fun handleOpenUrlEvent(json: JSONObject) {
        val targetDevice = optNonNullString(json, "target_device")
        if (targetDevice != prefs.deviceId) return

        val url = optNonNullString(json, "url")
        if (!UrlValidator.isSafeHttpUrl(url)) return

        val dedupeKey = optNonNullString(json, "id").ifEmpty { url }
        if (!openUrlDeduper.shouldAccept(dedupeKey, SystemClock.elapsedRealtime())) return

        val label = optNonNullString(json, "label").ifEmpty { "Open link from VoxLoop" }

        mainHandler.post {
            dispatchOpenUrlOnMainThread(label, url)
        }
    }

    private fun dispatchOpenUrlOnMainThread(label: String, url: String) {
        val decision = OpenUrlLaunchPolicy.decide(
            url = url,
            allowRemoteOpen = prefs.allowRemoteOpen,
            isAppInForeground = VoxLoopStateBus.isAppInForeground,
            canDrawOverlays = Settings.canDrawOverlays(this),
        ) ?: return

        val browserIntent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }

        when (decision.mode) {
            OpenUrlLaunchMode.DIRECT_FOREGROUND -> {
                try {
                    Log.d(TAG, "Opening URL directly in foreground: $url")
                    startActivity(browserIntent)
                    return
                } catch (err: Exception) {
                    Log.w(TAG, "Direct foreground open_url launch failed, falling back to notification", err)
                }
            }
            OpenUrlLaunchMode.TRAMPOLINE_BACKGROUND -> {
                Log.d(TAG, "Opening URL via trampoline from background: $url")
                launchOpenUrlTrampoline(
                    url = url,
                    label = label,
                    onFailure = {
                        postOpenUrlNotification(
                            label = label,
                            url = url,
                            viewIntent = browserIntent,
                            missingOverlayHint = decision.missingOverlayHint,
                        )
                    },
                )
                return
            }
            OpenUrlLaunchMode.NOTIFICATION_ONLY -> Unit
        }

        postOpenUrlNotification(
            label = label,
            url = url,
            viewIntent = browserIntent,
            missingOverlayHint = decision.missingOverlayHint,
        )
    }

    private fun launchOpenUrlTrampoline(
        url: String,
        label: String,
        onFailure: () -> Unit,
    ) {
        val trampolineIntent = OpenUrlTrampolineActivity.createIntent(this, url, label)
        val canDrawOverlays = Settings.canDrawOverlays(this)
        val hasVisibleOverlay = VoxLoopStateBus.state.value.floatingBubbleVisible

        if (canDrawOverlays && !hasVisibleOverlay) {
            val tempOverlay = attachTempBalOverlay()
            if (tempOverlay != null) {
                mainHandler.postDelayed(
                    { removeTempBalOverlay(tempOverlay) },
                    BAL_OVERLAY_CLEANUP_DELAY_MS,
                )
                mainHandler.postDelayed(
                    {
                        if (!serviceDestroyed) {
                            startTrampolineWithFallback(trampolineIntent, onFailure)
                        }
                    },
                    BAL_OVERLAY_LAUNCH_DELAY_MS,
                )
                return
            }
        }

        startTrampolineWithFallback(trampolineIntent, onFailure)
    }

    private fun attachTempBalOverlay(): View? {
        val wm = getSystemService(WindowManager::class.java) ?: return null
        val view = View(this)
        val params = WindowManager.LayoutParams(
            1,
            1,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = 0
            y = 0
        }
        return runCatching {
            wm.addView(view, params)
            tempBalOverlayViews.add(view)
            view
        }.onFailure { err ->
            Log.w(TAG, "Failed to attach temporary BAL overlay window", err)
        }.getOrNull()
    }

    private fun removeTempBalOverlay(view: View) {
        if (!tempBalOverlayViews.remove(view)) return
        val wm = getSystemService(WindowManager::class.java) ?: return
        runCatching { wm.removeViewImmediate(view) }
            .onFailure {
                runCatching { wm.removeView(view) }
            }
    }

    private fun removeAllTempBalOverlays() {
        val wm = getSystemService(WindowManager::class.java)
        val snapshot = tempBalOverlayViews.toList()
        tempBalOverlayViews.clear()
        if (wm == null) return
        for (view in snapshot) {
            runCatching { wm.removeViewImmediate(view) }
                .onFailure {
                    runCatching { wm.removeView(view) }
                }
        }
    }

    private fun startTrampolineWithFallback(
        trampolineIntent: Intent,
        onFailure: () -> Unit,
    ) {
        try {
            startActivity(trampolineIntent)
            return
        } catch (err: Exception) {
            Log.w(TAG, "Direct trampoline startActivity failed, trying PendingIntent fallback", err)
        }

        try {
            val requestCode = alertNotificationId.incrementAndGet()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                val creatorBundle = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
                    ActivityOptions.makeBasic()
                        .setPendingIntentCreatorBackgroundActivityStartMode(
                            ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED,
                        )
                        .toBundle()
                } else {
                    null
                }
                val senderBundle = ActivityOptions.makeBasic()
                    .setPendingIntentBackgroundActivityStartMode(
                        ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED,
                    )
                    .toBundle()
                val pendingIntent = PendingIntent.getActivity(
                    this,
                    requestCode,
                    trampolineIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                    creatorBundle,
                )
                pendingIntent.send(this, 0, null, null, null, null, senderBundle)
            } else {
                val pendingIntent = PendingIntent.getActivity(
                    this,
                    requestCode,
                    trampolineIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
                pendingIntent.send()
            }
        } catch (err: Exception) {
            Log.w(TAG, "PendingIntent trampoline fallback failed, falling back to notification", err)
            onFailure()
        }
    }

    private fun postOpenUrlNotification(
        label: String,
        url: String,
        viewIntent: Intent,
        missingOverlayHint: Boolean = false,
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS)
            != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }

        val notifId = alertNotificationId.incrementAndGet()
        val pendingIntent = PendingIntent.getActivity(
            this,
            notifId,
            viewIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val bigText = OpenUrlLaunchPolicy.buildNotificationBigText(url, missingOverlayHint)

        val notification = NotificationCompat.Builder(this, CHANNEL_ALERTS)
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(ContextCompat.getColor(this, R.color.vi_signal))
            .setContentTitle(label)
            .setContentText(url)
            .setStyle(NotificationCompat.BigTextStyle().bigText(bigText))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_RECOMMENDATION)
            .setAutoCancel(true)
            .setContentIntent(pendingIntent)
            .build()

        runCatching { notificationManager.notify(notifId, notification) }
            .onFailure { Log.w(TAG, "Failed posting open_url notification", it) }
    }

    private suspend fun handleCapturedUtterance(
        wavBytes: ByteArray,
        isPtt: Boolean,
        recordingStartedElapsedMs: Long,
        pendingAttachmentUploadJob: Job? = null,
        utteranceGen: Long = liveTargetUtteranceGen.get(),
        initialOverride: QuickPickSession? = null,
    ) {
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) {
            clearLiveTargetTrackingIfGeneration(utteranceGen)
            return
        }
        val token = prefs.token
        val deviceId = prefs.deviceId

        synchronized(liveTargetLock) {
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
        }

        VoxLoopStateBus.update { it.copy(transcribing = true, error = null) }
        maybeUpdateNotification(force = true)

        var transcribedLen = 0
        var speakerScore: Double? = null
        try {
            val result = apiClient.transcribeWav(serverUrl, token, wavBytes, isPtt = isPtt)
            coroutineContext.ensureActive()
            transcribedLen = result.text.length
            speakerScore = result.speakerScore
            if (result.speakerRejected) {
                if (isPtt) {
                    clearPendingRecordingAttachments()
                }
                val scoreStr = result.speakerScore?.let { String.format(Locale.US, " (%.2f)", it) } ?: ""
                val rejectLabel = "Voice Lock ignored clip$scoreStr"
                emitDiagnosticAsync(
                    event = "vad_utterance_result",
                    fields = mapOf(
                        "isPtt" to isPtt,
                        "textLen" to result.text.length,
                        "speakerRejected" to true,
                        "speakerScore" to result.speakerScore,
                        "routeOutcome" to "speaker_rejected",
                        "error" to null,
                    ),
                )
                VoxLoopStateBus.update {
                    it.copy(
                        transcribing = false,
                        lastTranscript = "",
                        lastRouteLabel = rejectLabel,
                    )
                }
                mainHandler.post {
                    Toast.makeText(
                        this@VoxLoopForegroundService,
                        rejectLabel,
                        Toast.LENGTH_SHORT,
                    ).show()
                }
                maybeUpdateNotification(force = true)
                return
            }
            val transcript = result.text
            if (transcript.isBlank()) {
                if (isPtt) {
                    Log.w(TAG, "Manual PTT transcription returned empty transcript (wavBytes=${wavBytes.size})")
                    clearPendingRecordingAttachments()
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "No speech detected.",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                }
                emitDiagnosticAsync(
                    event = "vad_utterance_result",
                    fields = mapOf(
                        "isPtt" to isPtt,
                        "textLen" to 0,
                        "speakerRejected" to false,
                        "speakerScore" to result.speakerScore,
                        "routeOutcome" to "empty_transcript",
                        "error" to null,
                    ),
                )
                VoxLoopStateBus.update { it.copy(transcribing = false) }
                maybeUpdateNotification(force = true)
                return
            }

            if (VoiceCommandParser.isCancelUtteranceCommand(transcript)) {
                clearPendingRecordingAttachments()
                emitDiagnosticAsync(
                    event = "vad_utterance_result",
                    fields = mapOf(
                        "isPtt" to isPtt,
                        "textLen" to transcript.length,
                        "speakerRejected" to false,
                        "speakerScore" to result.speakerScore,
                        "routeOutcome" to "cancelled_by_voice",
                        "error" to null,
                    ),
                )
                VoxLoopStateBus.update {
                    it.copy(
                        transcribing = false,
                        lastTranscript = "",
                        lastRouteLabel = "Cancelled",
                        error = null,
                    )
                }
                maybeUpdateNotification(force = true)
                return
            }

            if (isPinnedActive() && VoiceCommandParser.isUnpinCommand(transcript)) {
                clearPendingRecordingAttachments()
                clearPinnedTarget()
                emitDiagnosticAsync(
                    event = "vad_utterance_result",
                    fields = mapOf(
                        "isPtt" to isPtt,
                        "textLen" to transcript.length,
                        "speakerRejected" to false,
                        "speakerScore" to result.speakerScore,
                        "routeOutcome" to "unpinned_by_voice",
                        "error" to null,
                    ),
                )
                VoxLoopStateBus.update {
                    it.copy(
                        transcribing = false,
                        lastTranscript = "",
                        lastRouteLabel = "Unpinned",
                        error = null,
                    )
                }
                mainHandler.post {
                    Toast.makeText(
                        this@VoxLoopForegroundService,
                        "Session unpinned",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
                maybeUpdateNotification(force = true)
                return
            }

            val switchQuery = if (isPinnedActive()) {
                null
            } else {
                VoiceCommandParser.parseSwitchChatCommand(transcript)
            }
            if (switchQuery != null) {
                val matched = apiClient.matchDispatchTarget(serverUrl, token, switchQuery)
                coroutineContext.ensureActive()
                if (matched != null) {
                    performChatSwitch(
                        transcript = transcript,
                        session = matched,
                        isPtt = isPtt,
                        speakerScore = result.speakerScore,
                    )
                } else {
                    val unmatchedMsg = "No session matched \"$switchQuery\""
                    emitDiagnosticAsync(
                        event = "vad_utterance_result",
                        fields = mapOf(
                            "isPtt" to isPtt,
                            "textLen" to transcript.length,
                            "speakerRejected" to false,
                            "speakerScore" to result.speakerScore,
                            "routeOutcome" to unmatchedMsg,
                            "error" to unmatchedMsg,
                        ),
                    )
                    VoxLoopStateBus.update {
                        it.copy(
                            transcribing = false,
                            lastTranscript = transcript,
                            lastRouteLabel = unmatchedMsg,
                            error = unmatchedMsg,
                        )
                    }
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            unmatchedMsg,
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                }
                return
            }

            if (pendingAttachmentUploadJob != null && pendingAttachmentUploadJob.isActive) {
                withTimeoutOrNull(ATTACHMENT_UPLOAD_WAIT_MS) {
                    pendingAttachmentUploadJob.join()
                }
            }

            val attachmentIds = LinkedHashSet<String>()
            attachmentIds.addAll(drainPendingRecordingAttachments())
            attachmentIds.addAll(VoxLoopStateBus.drainSharedAttachments())
            val sharedTextPrefix = drainPendingSharedTextPrefix()

            if (attachmentIds.isEmpty() && ScreenshotTriggerDetector.shouldAutoAttachScreenshot(transcript)) {
                if (RecentScreenshotFinder.hasScreenshotFolderPermission(this, prefs)) {
                    val screenshotUri = RecentScreenshotFinder.findLatestScreenshotUri(
                        context = this,
                        prefs = prefs,
                        maxAgeMs = RecentScreenshotFinder.DEFAULT_MAX_AGE_MS,
                    )
                    if (screenshotUri == null) {
                        mainHandler.post {
                            Toast.makeText(
                                this@VoxLoopForegroundService,
                                "No recent screenshot in your linked folder — take a screenshot first, then ask again.",
                                Toast.LENGTH_LONG,
                            ).show()
                        }
                    } else {
                        val encodedResult = ImageAttachmentEncoder.encodeImageUri(
                            context = this@VoxLoopForegroundService,
                            uri = screenshotUri,
                            filenameHint = "screenshot.jpg",
                            maxDimPx = ImageAttachmentEncoder.DEFAULT_MAX_DIM_PX,
                            jpegQuality = ImageAttachmentEncoder.DEFAULT_JPEG_QUALITY,
                        )
                        val encoded = encodedResult.getOrNull()
                        if (encoded == null) {
                            val err = encodedResult.exceptionOrNull()
                            val reason = ImageAttachmentEncoder.shortErrorReason(err)
                            Log.w(TAG, "Voice-triggered screenshot read failed: $reason", err)
                            mainHandler.post {
                                Toast.makeText(
                                    this@VoxLoopForegroundService,
                                    "Couldn't read screenshot: $reason",
                                    Toast.LENGTH_LONG,
                                ).show()
                            }
                        } else {
                            val autoId = runCatching {
                                apiClient.uploadAttachment(
                                    serverUrl = serverUrl,
                                    token = token,
                                    fileBytes = encoded.bytes,
                                    filename = encoded.filename,
                                    mime = encoded.mime,
                                ).id
                            }.onFailure { err ->
                                Log.w(TAG, "Voice-triggered screenshot upload failed", err)
                            }.getOrNull()
                            if (!autoId.isNullOrEmpty()) {
                                attachmentIds.add(autoId)
                            }
                        }
                    }
                } else {
                    mainHandler.post {
                        Toast.makeText(
                            this@VoxLoopForegroundService,
                            "Pick your Screenshots folder in VoxLoop Settings → Server & Devices.",
                            Toast.LENGTH_LONG,
                        ).show()
                    }
                }
            }

            mainHandler.post {
                floatingBubble?.setScreenshotAttached(attached = false)
            }

            coroutineContext.ensureActive()
            val manualOverride = if (liveTargetUtteranceGen.get() == utteranceGen) {
                liveTargetOverride ?: initialOverride
            } else {
                initialOverride
            }
            val routeLabel = routeTranscript(
                serverUrl = serverUrl,
                token = token,
                deviceId = deviceId,
                transcript = transcript,
                recordingStartedElapsedMs = recordingStartedElapsedMs,
                attachmentIds = attachmentIds.toList(),
                sharedTextPrefix = sharedTextPrefix,
                isPtt = isPtt,
                speakerScore = result.speakerScore,
                manualOverride = manualOverride,
            ) ?: return
            emitDiagnosticAsync(
                event = "vad_utterance_result",
                fields = mapOf(
                    "isPtt" to isPtt,
                    "textLen" to transcript.length,
                    "speakerRejected" to false,
                    "speakerScore" to result.speakerScore,
                    "routeOutcome" to routeLabel,
                    "error" to null,
                ),
            )
            VoxLoopStateBus.update {
                it.copy(
                    transcribing = false,
                    lastTranscript = transcript,
                    lastRouteLabel = routeLabel,
                    error = null,
                )
            }
        } catch (err: CancellationException) {
            if (isPtt) {
                clearPendingRecordingAttachments()
            }
            VoxLoopStateBus.update {
                it.copy(
                    transcribing = false,
                    lastRouteLabel = "Cancelled",
                    error = null,
                )
            }
            throw err
        } catch (err: Exception) {
            Log.w(TAG, "Utterance pipeline failed (isPtt=$isPtt)", err)
            val errMsg = err.message?.takeIf { it.isNotBlank() } ?: "Voice send failed"
            emitDiagnosticAsync(
                event = "vad_utterance_result",
                fields = mapOf(
                    "isPtt" to isPtt,
                    "textLen" to transcribedLen,
                    "speakerRejected" to false,
                    "speakerScore" to speakerScore,
                    "routeOutcome" to "error",
                    "error" to errMsg,
                ),
            )
            VoxLoopStateBus.update {
                it.copy(
                    transcribing = false,
                    error = errMsg,
                )
            }
            if (isPtt) {
                mainHandler.post {
                    Toast.makeText(
                        this@VoxLoopForegroundService,
                        errMsg,
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            }
        } finally {
            clearLiveTargetTrackingIfGeneration(utteranceGen)
            maybeUpdateNotification(force = true)
        }
    }

    private fun performChatSwitch(
        transcript: String,
        session: DispatchMatchResult,
        isPtt: Boolean,
        speakerScore: Double?,
    ) {
        val sessionLabel = session.displayName
        val nowElapsedMs = SystemClock.elapsedRealtime()
        recordSessionInteraction(session.peer, System.currentTimeMillis())
        updateStickyTarget(
            peer = session.peer,
            source = session.source,
            label = sessionLabel,
            nowMs = nowElapsedMs,
        )
        VoxLoopStateBus.emitChatSwitch(session.peer, sessionLabel)
        val routeOutcome = "Switched chat to $sessionLabel"
        emitDiagnosticAsync(
            event = "vad_utterance_result",
            fields = mapOf(
                "isPtt" to isPtt,
                "textLen" to transcript.length,
                "speakerRejected" to false,
                "speakerScore" to speakerScore,
                "routeOutcome" to routeOutcome,
                "error" to null,
            ),
        )
        VoxLoopStateBus.update {
            it.copy(
                transcribing = false,
                lastTranscript = transcript,
                lastRouteLabel = "Switched chat · $sessionLabel",
                error = null,
            )
        }
        mainHandler.post {
            Toast.makeText(
                this@VoxLoopForegroundService,
                routeOutcome,
                Toast.LENGTH_SHORT,
            ).show()
        }
    }

    private fun routeTranscript(
        serverUrl: String,
        token: String,
        deviceId: String,
        transcript: String,
        recordingStartedElapsedMs: Long,
        attachmentIds: List<String> = emptyList(),
        sharedTextPrefix: String? = null,
        isPtt: Boolean = false,
        speakerScore: Double? = null,
        manualOverride: QuickPickSession? = null,
    ): String? {
        val nowElapsed = SystemClock.elapsedRealtime()
        val nowWall = System.currentTimeMillis()
        val evalElapsedMs = if (recordingStartedElapsedMs > 0L) recordingStartedElapsedMs else nowElapsed
        val evalWallMs = nowWall - (nowElapsed - evalElapsedMs).coerceAtLeast(0L)
        val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = waitingMessages.values,
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )

        val attachmentSuffix = when {
            attachmentIds.isNotEmpty() && !sharedTextPrefix.isNullOrBlank() -> " (+attachment & shared)"
            attachmentIds.isNotEmpty() -> " (+attachment)"
            !sharedTextPrefix.isNullOrBlank() -> " (+shared)"
            else -> ""
        }

        val hardPinned = resolveAndRefreshPinnedTarget()

        val match: DispatchMatchResult? = if (hardPinned != null) {
            null
        } else {
            if (manualOverride != null) {
                val outgoingText = SharedContentResolver.prependSharedTextPrefix(sharedTextPrefix, transcript)
                val targetAsk = latestAsk?.takeIf { it.agentPeer == manualOverride.peer }
                if (targetAsk != null) {
                    apiClient.replyToMessage(
                        serverUrl = serverUrl,
                        token = token,
                        messageId = targetAsk.id,
                        text = outgoingText,
                        deviceId = deviceId,
                        attachmentIds = attachmentIds,
                    )
                    waitingMessages.remove(targetAsk.id)
                    notifyAutoAckTracker.forget(targetAsk.id)
                    removePendingPopover(targetAsk.id)
                    ttsPlayer.cancelMessage(targetAsk.id)
                    mainHandler.post { floatingBubble?.dismissReplyPopover(targetAsk.id) }
                    recordSessionInteraction(targetAsk.agentPeer, System.currentTimeMillis())
                    updateStickyTarget(
                        peer = targetAsk.agentPeer,
                        source = manualOverride.source,
                        label = manualOverride.label,
                        nowMs = SystemClock.elapsedRealtime(),
                    )
                    return "Replied to ${manualOverride.label}$attachmentSuffix"
                }
                val resolvedSource = manualOverride.source
                    ?: cachedSessions.firstOrNull { it.peer == manualOverride.peer }?.source
                    ?: runCatching {
                        apiClient.findSessionSource(serverUrl, token, manualOverride.peer)
                    }.getOrNull()
                    ?: DEFAULT_DISPATCH_SOURCE
                apiClient.sendDispatch(
                    serverUrl = serverUrl,
                    token = token,
                    peer = manualOverride.peer,
                    source = resolvedSource,
                    text = outgoingText,
                    deviceId = deviceId,
                    attachmentIds = attachmentIds,
                )
                recordSessionInteraction(manualOverride.peer, System.currentTimeMillis())
                updateStickyTarget(
                    peer = manualOverride.peer,
                    source = resolvedSource,
                    label = manualOverride.label,
                    nowMs = SystemClock.elapsedRealtime(),
                )
                return "Sent to ${manualOverride.label}$attachmentSuffix"
            }

            val activeSticky = stickyRouter.activeTarget(evalElapsedMs)
            val notifyForMatcher = StickyConversationRouter.eligibleFreshNotifyForMatcher(
                latestAsk = latestAsk,
                latestNotify = latestNotify,
                sticky = activeSticky,
                atElapsedMs = evalElapsedMs,
                atWallMs = evalWallMs,
            )
            val notifyAgeSecs = notifyForMatcher?.let {
                StickyConversationRouter.effectiveNotifyAgeSecs(it, evalElapsedMs, evalWallMs)
            }

            val hasLocalFallback = latestAsk != null || activeSticky != null || notifyForMatcher != null
            val computedMatch = if (hasLocalFallback) {
                runCatching {
                    apiClient.matchDispatch(
                        serverUrl = serverUrl,
                        token = token,
                        transcript = transcript,
                        activeNotifyPeer = notifyForMatcher?.agentPeer,
                        activeNotifyAgeSecs = notifyAgeSecs,
                    )
                }.getOrNull()
            } else {
                apiClient.matchDispatch(
                    serverUrl = serverUrl,
                    token = token,
                    transcript = transcript,
                )
            }

            val hasAttachments = attachmentIds.isNotEmpty() || !sharedTextPrefix.isNullOrBlank()
            if (computedMatch != null &&
                VoiceCommandParser.isBareSessionAddress(
                    explicitAddress = computedMatch.explicitAddress,
                    cleanedBody = computedMatch.cleanedBody,
                    hasAttachments = hasAttachments,
                )
            ) {
                performChatSwitch(
                    transcript = transcript,
                    session = computedMatch,
                    isPtt = isPtt,
                    speakerScore = speakerScore,
                )
                return null
            }
            computedMatch
        }

        return when (
            val decision = stickyRouter.resolve(
                transcript = transcript,
                match = match,
                latestAsk = latestAsk,
                latestNotify = latestNotify,
                atElapsedMs = evalElapsedMs,
                atWallMs = evalWallMs,
                hardPinned = hardPinned,
            )
        ) {
            is TranscriptRouteDecision.ReplyMessage -> {
                val outgoingText = SharedContentResolver.prependSharedTextPrefix(sharedTextPrefix, decision.text)
                apiClient.replyToMessage(
                    serverUrl = serverUrl,
                    token = token,
                    messageId = decision.message.id,
                    text = outgoingText,
                    deviceId = deviceId,
                    attachmentIds = attachmentIds,
                )
                waitingMessages.remove(decision.message.id)
                notifyAutoAckTracker.forget(decision.message.id)
                removePendingPopover(decision.message.id)
                ttsPlayer.cancelMessage(decision.message.id)
                mainHandler.post { floatingBubble?.dismissReplyPopover(decision.message.id) }
                recordSessionInteraction(decision.message.agentPeer, System.currentTimeMillis())
                updateStickyTarget(
                    peer = decision.message.agentPeer,
                    source = decision.source,
                    label = decision.label,
                    nowMs = SystemClock.elapsedRealtime(),
                )
                "Replied to ${decision.label}$attachmentSuffix"
            }
            is TranscriptRouteDecision.SendDispatch -> {
                val outgoingText = SharedContentResolver.prependSharedTextPrefix(sharedTextPrefix, decision.text)
                val resolvedSource = decision.source
                    ?: cachedSessions.firstOrNull { it.peer == decision.peer }?.source
                    ?: runCatching {
                        apiClient.findSessionSource(serverUrl, token, decision.peer)
                    }.getOrNull()
                    ?: DEFAULT_DISPATCH_SOURCE
                apiClient.sendDispatch(
                    serverUrl = serverUrl,
                    token = token,
                    peer = decision.peer,
                    source = resolvedSource,
                    text = outgoingText,
                    deviceId = deviceId,
                    attachmentIds = attachmentIds,
                )
                recordSessionInteraction(decision.peer, System.currentTimeMillis())
                updateStickyTarget(
                    peer = decision.peer,
                    source = resolvedSource,
                    label = decision.label,
                    nowMs = SystemClock.elapsedRealtime(),
                )
                "Sent to ${decision.label}$attachmentSuffix"
            }
            TranscriptRouteDecision.Unmatched -> {
                throw IllegalStateException("No active agent matched: \"$transcript\"")
            }
        }
    }

    private fun updateStickyTarget(
        peer: String,
        source: String?,
        label: String,
        nowMs: Long,
    ) {
        val target = stickyRouter.recordRoutedTarget(peer, source, label, nowMs)
        VoxLoopStateBus.update { it.copy(stickyTargetLabel = target.label) }
        stickyExpiryJob?.cancel()
        stickyExpiryJob = scope.launch {
            while (isActive) {
                val nowElapsed = SystemClock.elapsedRealtime()
                val active = stickyRouter.activeTarget(nowElapsed)
                if (active != null) {
                    val remainingMs = (STICKY_TARGET_TTL_MS - (nowElapsed - active.addressedAtMs))
                        .coerceAtLeast(10L)
                    delay(remainingMs)
                    continue
                }
                if (isRecordingOrRoutingActive()) {
                    delay(1_000L)
                    continue
                }
                break
            }
            if (!isRecordingOrRoutingActive() && stickyRouter.clearIfExpired(SystemClock.elapsedRealtime())) {
                VoxLoopStateBus.update { it.copy(stickyTargetLabel = null) }
                maybeUpdateNotification()
            }
        }
    }

    private fun clearStickyTarget() {
        stickyExpiryJob?.cancel()
        stickyExpiryJob = null
        stickyRouter.clear()
        VoxLoopStateBus.update { it.copy(stickyTargetLabel = null) }
    }

    private fun isPinnedActive(): Boolean = !VoxLoopStateBus.state.value.pinnedPeer.isNullOrBlank()

    private fun syncPinnedTargetFromPrefs() {
        val peer = prefs.pinnedPeer.takeIf { it.isNotBlank() }
        val label = if (peer != null) prefs.pinnedLabel.ifBlank { peer } else null
        val source = if (peer != null) prefs.pinnedSource.takeIf { it.isNotBlank() } else null
        VoxLoopStateBus.update { st ->
            st.copy(
                pinnedPeer = peer,
                pinnedLabel = label,
                pinnedSource = source,
            )
        }
    }

    private fun resolveAndRefreshPinnedTarget(): StickyTarget? {
        val st = VoxLoopStateBus.state.value
        val peer = st.pinnedPeer?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val currentLabel = st.pinnedLabel?.trim()?.takeIf { it.isNotEmpty() } ?: peer
        val currentSource = st.pinnedSource?.trim()?.takeIf { it.isNotEmpty() }
        val cached = cachedSessions.firstOrNull { it.peer == peer }
        val cleanCachedLabel = cached?.let { session ->
            session.nickname?.trim()?.takeIf { it.isNotEmpty() }
                ?: session.title?.trim()?.takeIf { it.isNotEmpty() }
                ?: session.project?.trim()?.takeIf { it.isNotEmpty() }
        }
        val cleanCachedSource = cached?.source?.trim()?.takeIf { it.isNotEmpty() }
        val resolvedLabel = cleanCachedLabel ?: currentLabel
        val resolvedSource = currentSource ?: cleanCachedSource
        if (resolvedLabel != currentLabel || resolvedSource != currentSource) {
            prefs.savePinnedTarget(peer, resolvedLabel, resolvedSource)
            VoxLoopStateBus.update { cur ->
                if (cur.pinnedPeer == peer) {
                    val isLive = cur.manualRecording ||
                        (cur.alwaysListening && cur.vadPhase == VadPhase.SPEAKING) ||
                        cur.transcribing
                    cur.copy(
                        pinnedLabel = resolvedLabel,
                        pinnedSource = resolvedSource,
                        liveTargetLabel = if (isLive && cur.liveTargetPeer == peer) {
                            formatQuickPickLabel(resolvedLabel)
                        } else {
                            cur.liveTargetLabel
                        },
                    )
                } else {
                    cur
                }
            }
        }
        return StickyTarget(
            peer = peer,
            source = resolvedSource,
            label = resolvedLabel,
            addressedAtMs = 0L,
        )
    }

    fun setPinnedTarget(peer: String, label: String, source: String?): Boolean {
        val trimmedPeer = peer.trim()
        if (trimmedPeer.isEmpty()) return false
        val cached = cachedSessions.firstOrNull { it.peer == trimmedPeer }
        val resolvedLabel = label.trim().ifEmpty {
            cached?.let { session ->
                session.nickname?.trim()?.takeIf { it.isNotEmpty() }
                    ?: session.title?.trim()?.takeIf { it.isNotEmpty() }
                    ?: session.project?.trim()?.takeIf { it.isNotEmpty() }
            } ?: trimmedPeer
        }
        val resolvedSource = source?.trim()?.takeIf { it.isNotEmpty() }
            ?: cached?.source?.trim()?.takeIf { it.isNotEmpty() }
        prefs.savePinnedTarget(trimmedPeer, resolvedLabel, resolvedSource)
        synchronized(liveTargetLock) {
            liveTargetOverride = null
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
        }
        val shortLabel = formatQuickPickLabel(resolvedLabel)
        VoxLoopStateBus.update { st ->
            val isLive = st.manualRecording ||
                (st.alwaysListening && st.vadPhase == VadPhase.SPEAKING) ||
                st.transcribing
            st.copy(
                pinnedPeer = trimmedPeer,
                pinnedLabel = resolvedLabel,
                pinnedSource = resolvedSource,
                liveTargetPeer = if (isLive) trimmedPeer else st.liveTargetPeer,
                liveTargetLabel = if (isLive) shortLabel else st.liveTargetLabel,
                liveTargetLocked = if (isLive) true else st.liveTargetLocked,
                quickPickSessions = if (isLive) {
                    listOf(QuickPickSession(trimmedPeer, shortLabel, resolvedSource))
                } else {
                    st.quickPickSessions
                },
            )
        }
        maybeUpdateNotification(force = true)
        mainHandler.post { floatingBubble?.refreshQuickPickStrip() }
        return true
    }

    fun clearPinnedTarget(): Boolean {
        prefs.clearPinnedTarget()
        VoxLoopStateBus.update { st ->
            st.copy(
                pinnedPeer = null,
                pinnedLabel = null,
                pinnedSource = null,
            )
        }
        val st = VoxLoopStateBus.state.value
        val isLive = st.manualRecording ||
            (st.alwaysListening && st.vadPhase == VadPhase.SPEAKING) ||
            st.transcribing
        if (isLive) {
            beginLiveTargetTracking(activeRecordingStartedElapsedMs)
        }
        maybeUpdateNotification(force = true)
        mainHandler.post { floatingBubble?.refreshQuickPickStrip() }
        return true
    }

    private fun refreshCachedSessionsAsync(force: Boolean = false) {
        if (serviceDestroyed || !::prefs.isInitialized || !::apiClient.isInitialized) return
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) return
        val nowMs = SystemClock.elapsedRealtime()
        if (!force && cachedSessions.isNotEmpty() && (nowMs - lastSessionsFetchElapsedMs) < SESSIONS_CACHE_TTL_MS) {
            return
        }
        if (!sessionsFetchInFlight.compareAndSet(false, true)) return
        val token = prefs.token
        scope.launch {
            try {
                val fetched = runCatching { apiClient.listSessions(serverUrl, token) }.getOrNull()
                val config = runCatching { apiClient.fetchDispatchConfig(serverUrl, token) }.getOrNull()
                if (config != null) {
                    cachedDefaultTarget = config.defaultTarget
                }
                if (fetched != null) {
                    cachedSessions = fetched
                    lastSessionsFetchElapsedMs = SystemClock.elapsedRealtime()
                    resolveAndRefreshPinnedTarget()
                }
                if (fetched != null || config != null) {
                    val hardPinned = resolveAndRefreshPinnedTarget()
                    val sessionsSnapshot = enrichedCachedSessions()
                    val st = VoxLoopStateBus.state.value
                    val isLive = st.manualRecording ||
                        (st.alwaysListening && st.vadPhase == VadPhase.SPEAKING) ||
                        st.transcribing
                    if (isLive && hardPinned != null) {
                        val shortLabel = formatQuickPickLabel(hardPinned.label)
                        VoxLoopStateBus.update { cur ->
                            val stillLive = cur.manualRecording ||
                                (cur.alwaysListening && cur.vadPhase == VadPhase.SPEAKING) ||
                                cur.transcribing
                            if (!stillLive || cur.pinnedPeer != hardPinned.peer) {
                                cur
                            } else {
                                cur.copy(
                                    liveTargetPeer = hardPinned.peer,
                                    liveTargetLabel = shortLabel,
                                    liveTargetLocked = true,
                                    quickPickSessions = listOf(
                                        QuickPickSession(hardPinned.peer, shortLabel, hardPinned.source),
                                    ),
                                )
                            }
                        }
                    } else if (isLive && VoxLoopPrefs.isLiveTargetPreviewEnabled(this@VoxLoopForegroundService)) {
                        val baselineTarget = if (st.liveTargetPeer == null) {
                            val currentElapsed = SystemClock.elapsedRealtime()
                            val currentWall = System.currentTimeMillis()
                            val startElapsed = activeRecordingStartedElapsedMs
                            val evalElapsed = if (startElapsed > 0L) startElapsed else currentElapsed
                            val evalWall = currentWall - (currentElapsed - evalElapsed).coerceAtLeast(0L)
                            val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
                                waitingMessages = waitingMessages.values,
                                recordingStartedElapsedMs = startElapsed,
                            )
                            val defaultTargetSession = StickyConversationRouter.resolveDefaultTargetSession(
                                defaultTarget = cachedDefaultTarget,
                                sessions = sessionsSnapshot,
                            )
                            StickyConversationRouter.resolveBaselineTarget(
                                latestAsk = latestAsk,
                                latestNotify = latestNotify,
                                sticky = stickyRouter.activeTarget(evalElapsed),
                                defaultTargetSession = defaultTargetSession,
                                atElapsedMs = evalElapsed,
                                atWallMs = evalWall,
                                sessions = sessionsSnapshot,
                            )
                        } else {
                            null
                        }
                        val effectiveActivePeer = st.liveTargetPeer ?: baselineTarget?.peer
                        val effectiveActiveLabel = st.liveTargetLabel ?: baselineTarget?.label
                        val effectiveActiveSource = liveTargetOverride?.source ?: baselineTarget?.source
                        val updatedQuickPicks = computeQuickPickSessions(
                            sessions = sessionsSnapshot,
                            activePeer = effectiveActivePeer,
                            limit = QUICK_PICK_LIMIT,
                            activeLabel = effectiveActiveLabel,
                            activeSource = effectiveActiveSource,
                        )
                        VoxLoopStateBus.update { cur ->
                            val stillLive = cur.manualRecording ||
                                (cur.alwaysListening && cur.vadPhase == VadPhase.SPEAKING) ||
                                cur.transcribing
                            if (!stillLive) {
                                cur
                            } else {
                                val resolvedPeer = cur.liveTargetPeer ?: baselineTarget?.peer
                                val resolvedLabel = cur.liveTargetLabel ?: baselineTarget?.label
                                cur.copy(
                                    liveTargetPeer = resolvedPeer,
                                    liveTargetLabel = resolvedLabel,
                                    quickPickSessions = updatedQuickPicks,
                                )
                            }
                        }
                    }
                }
            } finally {
                sessionsFetchInFlight.set(false)
            }
        }
    }

    private fun beginLiveTargetTracking(recordingStartedElapsedMs: Long) {
        val gen = liveTargetUtteranceGen.incrementAndGet()
        synchronized(liveTargetLock) {
            liveTargetOverride = null
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
        }
        val hardPinned = resolveAndRefreshPinnedTarget()
        if (hardPinned != null) {
            refreshCachedSessionsAsync(force = false)
            val shortLabel = formatQuickPickLabel(hardPinned.label)
            val pinnedPick = QuickPickSession(
                peer = hardPinned.peer,
                label = shortLabel,
                source = hardPinned.source,
            )
            if (liveTargetUtteranceGen.get() != gen) return
            VoxLoopStateBus.update { st ->
                st.copy(
                    liveTargetPeer = hardPinned.peer,
                    liveTargetLabel = shortLabel,
                    liveTargetLocked = true,
                    quickPickSessions = listOf(pinnedPick),
                )
            }
            return
        }
        if (!VoxLoopPrefs.isLiveTargetPreviewEnabled(this)) {
            clearLiveTargetBusState()
            return
        }
        refreshCachedSessionsAsync(force = false)

        val nowElapsed = SystemClock.elapsedRealtime()
        val nowWall = System.currentTimeMillis()
        val evalElapsedMs = if (recordingStartedElapsedMs > 0L) recordingStartedElapsedMs else nowElapsed
        val evalWallMs = nowWall - (nowElapsed - evalElapsedMs).coerceAtLeast(0L)
        val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = waitingMessages.values,
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )
        val activeSticky = stickyRouter.activeTarget(evalElapsedMs)
        val sessions = enrichedCachedSessions()
        val defaultTargetSession = StickyConversationRouter.resolveDefaultTargetSession(
            defaultTarget = cachedDefaultTarget,
            sessions = sessions,
        )
        val baselineTarget = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = latestAsk,
            latestNotify = latestNotify,
            sticky = activeSticky,
            defaultTargetSession = defaultTargetSession,
            atElapsedMs = evalElapsedMs,
            atWallMs = evalWallMs,
            sessions = sessions,
        )

        val quickPicks = computeQuickPickSessions(
            sessions = sessions,
            activePeer = baselineTarget?.peer,
            limit = QUICK_PICK_LIMIT,
            activeLabel = baselineTarget?.label,
            activeSource = baselineTarget?.source,
        )
        val effectiveTarget = baselineTarget?.let { target ->
            quickPicks.firstOrNull { it.peer == target.peer } ?: target
        }

        if (liveTargetUtteranceGen.get() != gen) return
        VoxLoopStateBus.update { st ->
            st.copy(
                liveTargetPeer = effectiveTarget?.peer,
                liveTargetLabel = effectiveTarget?.label,
                liveTargetLocked = false,
                quickPickSessions = quickPicks,
            )
        }
    }

    private fun handleEarlySpeechSample(wavBytes: ByteArray) {
        if (serviceDestroyed || wavBytes.isEmpty()) return
        if (!VoxLoopPrefs.isLiveTargetPreviewEnabled(this)) return
        if (liveTargetOverride != null || isPinnedActive()) return
        val serverUrl = prefs.serverUrl
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) return
        val token = prefs.token
        val gen = liveTargetUtteranceGen.get()

        val job = scope.launch {
            try {
                val transcribe = apiClient.transcribeWav(
                    serverUrl = serverUrl,
                    token = token,
                    wavBytes = wavBytes,
                    isPtt = false,
                    verifySpeaker = false,
                )
                coroutineContext.ensureActive()
                if (liveTargetUtteranceGen.get() != gen || liveTargetOverride != null || isPinnedActive()) return@launch
                val transcript = transcribe.text.trim()
                if (transcript.isBlank()) return@launch

                val switchQuery = VoiceCommandParser.parseSwitchChatCommand(transcript)
                val match = if (switchQuery != null) {
                    apiClient.matchDispatchTarget(
                        serverUrl = serverUrl,
                        token = token,
                        targetQuery = switchQuery,
                    )
                } else {
                    apiClient.matchDispatch(
                        serverUrl = serverUrl,
                        token = token,
                        transcript = transcript,
                    )
                }
                coroutineContext.ensureActive()
                if (liveTargetUtteranceGen.get() != gen || liveTargetOverride != null || isPinnedActive()) return@launch
                if (match != null && match.explicitAddress && match.peer.isNotBlank()) {
                    val formattedLabel = formatQuickPickLabel(match.displayName.ifBlank { match.peer })
                    val quickPicks = computeQuickPickSessions(
                        sessions = enrichedCachedSessions(),
                        activePeer = match.peer,
                        limit = QUICK_PICK_LIMIT,
                        activeLabel = formattedLabel,
                        activeSource = match.source,
                    )
                    VoxLoopStateBus.update { st ->
                        if (liveTargetUtteranceGen.get() != gen || liveTargetOverride != null || isPinnedActive()) {
                            st
                        } else {
                            st.copy(
                                liveTargetPeer = match.peer,
                                liveTargetLabel = formattedLabel,
                                liveTargetLocked = false,
                                quickPickSessions = quickPicks,
                            )
                        }
                    }
                }
            } catch (_: CancellationException) {
                // Expected when utterance finishes, cancels, or user locks an override.
            } catch (err: Exception) {
                Log.d(TAG, "Early live target probe skipped: ${err.message}")
            }
        }

        synchronized(liveTargetLock) {
            if (liveTargetUtteranceGen.get() != gen || liveTargetOverride != null || isPinnedActive()) {
                job.cancel()
            } else {
                liveTargetProbeJob?.cancel()
                liveTargetProbeJob = job
            }
        }
    }

    fun selectLiveTargetOverride(peer: String): Boolean {
        if (isPinnedActive()) return false
        val trimmedPeer = peer.trim()
        if (trimmedPeer.isEmpty()) return false
        val currentState = VoxLoopStateBus.state.value
        val fromQuickPicks = currentState.quickPickSessions.firstOrNull { it.peer == trimmedPeer }
        val fromCached = cachedSessions.firstOrNull { it.peer == trimmedPeer }?.let {
            QuickPickSession(
                peer = it.peer,
                label = resolveQuickPickLabel(it),
                source = it.source?.trim()?.takeIf { src -> src.isNotEmpty() },
            )
        }
        val fromWaiting = waitingMessages.values.firstOrNull { it.agentPeer == trimmedPeer }?.let {
            QuickPickSession(
                peer = it.agentPeer,
                label = formatQuickPickLabel(it.displayLabel.ifBlank { it.agentPeer }),
                source = null,
            )
        }
        val selected = fromQuickPicks
            ?: fromCached
            ?: fromWaiting
            ?: QuickPickSession(
                peer = trimmedPeer,
                label = formatQuickPickLabel(trimmedPeer),
                source = null,
            )

        synchronized(liveTargetLock) {
            liveTargetOverride = selected
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
        }

        val updatedQuickPicks = computeQuickPickSessions(
            sessions = enrichedCachedSessions(),
            activePeer = selected.peer,
            limit = QUICK_PICK_LIMIT,
            activeLabel = selected.label,
            activeSource = selected.source,
        )
        VoxLoopStateBus.update { st ->
            st.copy(
                liveTargetPeer = selected.peer,
                liveTargetLabel = selected.label,
                liveTargetLocked = true,
                quickPickSessions = updatedQuickPicks,
            )
        }
        maybeUpdateNotification()
        return true
    }

    fun onLiveTargetPreviewSettingChanged(enabled: Boolean) {
        if (!enabled) {
            clearLiveTargetTracking()
        } else {
            val st = VoxLoopStateBus.state.value
            val isLive = st.manualRecording ||
                (st.alwaysListening && st.vadPhase == VadPhase.SPEAKING) ||
                st.transcribing
            if (isLive) {
                beginLiveTargetTracking(activeRecordingStartedElapsedMs)
            }
        }
        mainHandler.post {
            floatingBubble?.refreshQuickPickStrip()
        }
    }

    private fun clearLiveTargetTracking() {
        synchronized(liveTargetLock) {
            liveTargetOverride = null
            liveTargetProbeJob?.cancel()
            liveTargetProbeJob = null
        }
        clearLiveTargetBusState()
    }

    private fun clearLiveTargetTrackingIfGeneration(expectedGen: Long) {
        if (liveTargetUtteranceGen.get() == expectedGen) {
            clearLiveTargetTracking()
        }
    }

    private fun clearLiveTargetBusState() {
        VoxLoopStateBus.update { st ->
            if (st.liveTargetPeer == null &&
                st.liveTargetLabel == null &&
                !st.liveTargetLocked &&
                st.quickPickSessions.isEmpty()
            ) {
                st
            } else {
                st.copy(
                    liveTargetPeer = null,
                    liveTargetLabel = null,
                    liveTargetLocked = false,
                    quickPickSessions = emptyList(),
                )
            }
        }
    }

    private fun createNotificationChannels() {
        val liveChannel = NotificationChannel(
            CHANNEL_LIVE,
            getString(R.string.channel_live_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.channel_live_desc)
            setShowBadge(false)
        }

        val alertsChannel = NotificationChannel(
            CHANNEL_ALERTS,
            getString(R.string.channel_alerts_name),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = getString(R.string.channel_alerts_desc)
        }

        notificationManager.createNotificationChannel(liveChannel)
        notificationManager.createNotificationChannel(alertsChannel)
    }

    private fun notificationSlot2Mode(state: VoxLoopServiceState): String = when {
        (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) || state.transcribing -> "cancel"
        state.isPlayingTts -> "stop_tts"
        else -> if (state.floatingBubbleVisible) "hide_bubble" else "show_bubble"
    }

    private fun maybeUpdateNotification(force: Boolean = false) {
        if (serviceDestroyed || !::notificationManager.isInitialized) return
        val state = VoxLoopStateBus.state.value
        val dedupeKey = "${state.statusSummary()}|listen=${state.alwaysListening}|slot2=${notificationSlot2Mode(state)}"
        if (!force && dedupeKey == lastNotificationSummary) return
        lastNotificationSummary = dedupeKey
        runCatching {
            notificationManager.notify(LIVE_NOTIFICATION_ID, buildLiveNotification(state))
        }.onFailure { err ->
            Log.w(TAG, "Failed updating live notification", err)
        }
    }

    private fun buildLiveNotification(state: VoxLoopServiceState): Notification {
        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            this,
            100,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val toggleIntent = Intent(this, VoxLoopForegroundService::class.java).apply {
            action = ACTION_TOGGLE_LISTEN
        }
        val togglePending = PendingIntent.getService(
            this,
            101,
            toggleIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val toggleLabel = if (state.alwaysListening) {
            getString(R.string.action_mute)
        } else {
            getString(R.string.action_listen)
        }

        val slot2Label: String
        val slot2Pending: PendingIntent
        when {
            (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) || state.transcribing -> {
                val cancelIntent = Intent(this, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_CANCEL_HANDS_FREE
                }
                slot2Label = getString(R.string.action_cancel_utterance)
                slot2Pending = PendingIntent.getService(
                    this,
                    104,
                    cancelIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }
            state.isPlayingTts -> {
                val stopTtsIntent = Intent(this, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_STOP_TTS
                    putExtra(EXTRA_CLEAR_QUEUE, true)
                }
                slot2Label = getString(R.string.action_stop_speaking)
                slot2Pending = PendingIntent.getService(
                    this,
                    105,
                    stopTtsIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }
            else -> {
                val toggleBubbleIntent = Intent(this, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_TOGGLE_FLOATING_BUBBLE
                }
                slot2Label = if (state.floatingBubbleVisible) {
                    getString(R.string.action_hide_bubble)
                } else {
                    getString(R.string.action_show_bubble)
                }
                slot2Pending = PendingIntent.getService(
                    this,
                    103,
                    toggleBubbleIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }
        }

        val stopIntent = Intent(this, VoxLoopForegroundService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPending = PendingIntent.getService(
            this,
            102,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_LIVE)
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(ContextCompat.getColor(this, R.color.vi_signal))
            .setContentTitle(getString(R.string.app_name))
            .setContentText(state.statusSummary())
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openPending)
            .addAction(0, toggleLabel, togglePending)
            .addAction(0, slot2Label, slot2Pending)
            .addAction(0, getString(R.string.action_stop_service), stopPending)
            .build()
    }

    private fun hasMicPermission(): Boolean {
        return ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        val pm = getSystemService(PowerManager::class.java) ?: return
        runCatching {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
                setReferenceCounted(false)
                acquire()
            }
        }.onFailure { err ->
            Log.w(TAG, "Failed acquiring partial wake lock", err)
        }
    }

    private fun releaseWakeLock() {
        val lock = wakeLock
        wakeLock = null
        if (lock != null && lock.isHeld) {
            runCatching { lock.release() }
        }
    }

    private fun rememberPendingPopover(message: BubblePopoverMessage) {
        synchronized(pendingPopoverLock) {
            pendingPopoverMessages.remove(message.messageId)
            pendingPopoverMessages[message.messageId] = message
            while (pendingPopoverMessages.size > MAX_PENDING_POPOVER_MESSAGES) {
                val oldestKey = pendingPopoverMessages.entries.iterator().next().key
                pendingPopoverMessages.remove(oldestKey)
            }
        }
    }

    private fun takePendingPopover(messageId: String): BubblePopoverMessage? {
        return synchronized(pendingPopoverLock) {
            pendingPopoverMessages.remove(messageId)
        }
    }

    private fun removePendingPopover(messageId: String) {
        synchronized(pendingPopoverLock) {
            pendingPopoverMessages.remove(messageId)
        }
    }

    private fun clearPendingPopovers() {
        synchronized(pendingPopoverLock) {
            pendingPopoverMessages.clear()
        }
    }

    private fun flushPendingCrashReportIfNeeded() {
        if (serviceDestroyed || !::prefs.isInitialized || !::apiClient.isInitialized) return
        if (!prefs.isConfigured()) return
        val pendingReport = CrashReporter.peekPendingReport(this) ?: return
        if (!crashReportUploadInFlight.compareAndSet(false, true)) return
        val serverUrl = prefs.serverUrl
        val token = prefs.token
        val deviceId = prefs.deviceId
        scope.launch {
            try {
                val uploaded = apiClient.postDiagnostics(
                    serverUrl = serverUrl,
                    token = token,
                    deviceId = deviceId,
                    event = "app_crash",
                    appVersion = BuildConfig.VERSION_NAME,
                    versionCode = BuildConfig.VERSION_CODE,
                    fields = mapOf("crash" to pendingReport),
                )
                if (uploaded) {
                    CrashReporter.clearPendingReportIfMatches(
                        this@VoxLoopForegroundService,
                        pendingReport,
                    )
                }
            } finally {
                crashReportUploadInFlight.set(false)
            }
        }
    }

    private fun emitDiagnosticAsync(event: String, fields: Map<String, Any?> = emptyMap()) {
        if (serviceDestroyed || !::prefs.isInitialized || !::apiClient.isInitialized) return
        if (!prefs.isConfigured()) return
        val serverUrl = prefs.serverUrl
        val token = prefs.token
        val deviceId = prefs.deviceId
        scope.launch {
            apiClient.postDiagnostics(
                serverUrl = serverUrl,
                token = token,
                deviceId = deviceId,
                event = event,
                appVersion = BuildConfig.VERSION_NAME,
                versionCode = BuildConfig.VERSION_CODE,
                fields = fields,
            )
        }
    }

    private fun syncVadHeartbeat() {
        val shouldRun = !serviceDestroyed && prefs.alwaysListening && prefs.isConfigured()
        synchronized(vadHeartbeatLock) {
            if (!shouldRun) {
                vadHeartbeatJob?.cancel()
                vadHeartbeatJob = null
                return
            }
            if (vadHeartbeatJob?.isActive == true) {
                return
            }
            vadHeartbeatJob = scope.launch {
                while (isActive && !serviceDestroyed) {
                    delay(VAD_HEARTBEAT_INTERVAL_MS)
                    if (!isActive || serviceDestroyed || !prefs.alwaysListening || !prefs.isConfigured()) {
                        break
                    }
                    val snap = vadRecorder.snapshotTelemetry(resetWindow = true)
                    val (isManualRec, activeTx) = synchronized(userSpeakingLock) {
                        manualRecording to activeTranscriptions
                    }
                    apiClient.postDiagnostics(
                        serverUrl = prefs.serverUrl,
                        token = prefs.token,
                        deviceId = prefs.deviceId,
                        event = "vad_heartbeat",
                        appVersion = BuildConfig.VERSION_NAME,
                        versionCode = BuildConfig.VERSION_CODE,
                        fields = mapOf(
                            "isRunning" to snap.isRunning,
                            "phase" to snap.vadPhase.name,
                            "framesRead" to snap.framesRead,
                            "recentPeakRms" to roundMetric(snap.recentPeakRms),
                            "recentAvgRms" to roundMetric(snap.recentAvgRms),
                            "noiseFloorRms" to roundMetric(snap.noiseFloorRms),
                            "onsetThreshold" to roundMetric(snap.onsetThreshold),
                            "ttsPlaying" to ourTtsPlaying.get(),
                            "webMicActive" to webMicActive.get(),
                            "micForegroundBlocked" to micForegroundBlocked,
                            "manualRecording" to isManualRec,
                            "activeTranscriptions" to activeTx,
                            "silenced" to snap.silenced,
                            "evicted" to snap.evicted,
                            "deadFrames" to snap.deadFrames,
                            "recordingState" to snap.recordingState,
                        ),
                    )
                }
            }
        }
    }

    private fun cancelVadHeartbeat() {
        synchronized(vadHeartbeatLock) {
            vadHeartbeatJob?.cancel()
            vadHeartbeatJob = null
        }
    }

    private fun roundMetric(value: Float): Double {
        if (!value.isFinite()) return 0.0
        return Math.round(value * 100_000.0) / 100_000.0
    }

    private fun recordSessionInteraction(peer: String?, timestampMs: Long) {
        val trimmedPeer = peer?.trim()?.takeIf { it.isNotEmpty() } ?: return
        if (timestampMs <= 0L) return
        recentInteractionAtMs.merge(trimmedPeer, timestampMs, ::maxOf)
    }

    private fun enrichedCachedSessions(
        sessions: List<CachedSessionInfo> = cachedSessions,
    ): List<CachedSessionInfo> {
        if (recentInteractionAtMs.isEmpty()) return sessions
        return sessions.map { session ->
            val localInteractionAtMs = recentInteractionAtMs[session.peer.trim()] ?: 0L
            val merged = maxOf(session.lastInteractionAtMs, localInteractionAtMs)
            if (merged == session.lastInteractionAtMs) {
                session
            } else {
                session.copy(lastInteractionAtMs = merged)
            }
        }
    }

    private fun parseOptionalIsoMillis(iso: String): Long {
        if (iso.isBlank()) return 0L
        return try {
            Instant.parse(iso).toEpochMilli()
        } catch (_: Exception) {
            0L
        }
    }

    private fun parseIsoMillis(iso: String): Long {
        if (iso.isBlank()) return System.currentTimeMillis()
        return try {
            Instant.parse(iso).toEpochMilli()
        } catch (_: Exception) {
            System.currentTimeMillis()
        }
    }

    companion object {
        private const val TAG = "VoxLoopService"
        @Volatile private var activeInstance: VoxLoopForegroundService? = null
        const val CHANNEL_LIVE = "voxloop_live"
        const val CHANNEL_ALERTS = "voxloop_alerts"
        private const val LIVE_NOTIFICATION_ID = 1001
        private const val WAKE_LOCK_TAG = "voxloop:live_service"
        private const val STREAM_WATCHDOG_TIMEOUT_MS = 45_000L
        private const val BAL_OVERLAY_LAUNCH_DELAY_MS = 40L
        private const val BAL_OVERLAY_CLEANUP_DELAY_MS = 500L
        private const val ATTACHMENT_UPLOAD_WAIT_MS = 45_000L
        private const val WEB_MIC_AUTO_RELEASE_MS = 195_000L
        private const val WEB_MIC_SYNC_AWAIT_MS = 400L
        private const val HAL_REOPEN_SETTLE_MS = 200L
        private const val WEB_MIC_RELEASE_SETTLE_MS = 250L
        private const val AUDIO_TEARDOWN_WAIT_MS = 800L
        private const val VAD_HEARTBEAT_INTERVAL_MS = 20_000L
        private const val SESSIONS_CACHE_TTL_MS = 15_000L
        private const val QUICK_PICK_LIMIT = 3
        private const val MAX_PENDING_POPOVER_MESSAGES = 32
        private const val MAX_MESSAGE_AGENT_LABELS = 128
        private val VAD_RECOVERY_BACKOFF_MS = longArrayOf(1_500L, 3_000L, 5_000L, 10_000L)
        private const val DEFAULT_DISPATCH_SOURCE = "voxloop"
        const val STICKY_TARGET_TTL_MS = StickyConversationRouter.STICKY_TARGET_TTL_MS

        const val ACTION_START = "dev.voxloop.android.action.START"
        const val ACTION_STOP = "dev.voxloop.android.action.STOP"
        const val ACTION_TOGGLE_LISTEN = "dev.voxloop.android.action.TOGGLE_LISTEN"
        const val ACTION_SET_LISTENING = "dev.voxloop.android.action.SET_LISTENING"
        const val ACTION_SET_FLOATING_BUBBLE = "dev.voxloop.android.action.SET_FLOATING_BUBBLE"
        const val ACTION_TOGGLE_FLOATING_BUBBLE = "dev.voxloop.android.action.TOGGLE_FLOATING_BUBBLE"
        const val ACTION_RECONFIGURE = "dev.voxloop.android.action.RECONFIGURE"
        const val ACTION_SET_WEB_MIC_ACTIVE = "dev.voxloop.android.action.SET_WEB_MIC_ACTIVE"
        const val ACTION_START_SHARED_RECORDING = "dev.voxloop.android.action.START_SHARED_RECORDING"
        const val ACTION_STOP_MANUAL_RECORDING_AND_SEND = "dev.voxloop.android.action.STOP_MANUAL_RECORDING_AND_SEND"
        const val ACTION_CANCEL_HANDS_FREE = "dev.voxloop.android.action.CANCEL_HANDS_FREE"
        const val ACTION_STOP_TTS = "dev.voxloop.android.action.STOP_TTS"
        const val ACTION_SET_PINNED_TARGET = "dev.voxloop.android.action.SET_PINNED_TARGET"
        const val ACTION_CLEAR_PINNED_TARGET = "dev.voxloop.android.action.CLEAR_PINNED_TARGET"
        const val EXTRA_ENABLED = "extra_enabled"
        const val EXTRA_WEB_MIC_ACTIVE = "extra_web_mic_active"
        const val EXTRA_CLAIM_ACTIVE_SPEAKER = "extra_claim_active_speaker"
        const val EXTRA_SHARED_MIME = "extra_shared_mime"
        const val EXTRA_SHARED_TEXT_PREFIX = "extra_shared_text_prefix"
        const val EXTRA_CLEAR_QUEUE = "extra_clear_queue"
        const val EXTRA_PINNED_PEER = "extra_pinned_peer"
        const val EXTRA_PINNED_LABEL = "extra_pinned_label"
        const val EXTRA_PINNED_SOURCE = "extra_pinned_source"

        fun setWebMicActiveImmediateIfRunning(active: Boolean) {
            activeInstance?.updateWebMicActiveState(
                active = active,
                awaitCompletionMs = if (active) WEB_MIC_SYNC_AWAIT_MS else 0L,
                resumeVadIfNeeded = !active,
            )
        }

        fun setWebMicActive(context: Context, active: Boolean) {
            val runningInstance = activeInstance
            if (runningInstance != null) {
                runningInstance.updateWebMicActiveState(
                    active = active,
                    awaitCompletionMs = 0L,
                    resumeVadIfNeeded = !active,
                )
                return
            }
            if (!VoxLoopStateBus.state.value.serviceRunning) {
                return
            }
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_SET_WEB_MIC_ACTIVE
                putExtra(EXTRA_WEB_MIC_ACTIVE, active)
            }
            safeStartForegroundService(context, intent, "setWebMicActive($active)")
        }

        fun startOrUpdate(
            context: Context,
            action: String = ACTION_START,
            claimActiveSpeaker: Boolean = false,
        ) {
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                this.action = action
                if (claimActiveSpeaker) {
                    putExtra(EXTRA_CLAIM_ACTIVE_SPEAKER, true)
                }
            }
            safeStartForegroundService(context, intent, "startOrUpdate($action)")
        }

        fun setListening(context: Context, enabled: Boolean) {
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_SET_LISTENING
                putExtra(EXTRA_ENABLED, enabled)
            }
            safeStartForegroundService(context, intent, "setListening($enabled)")
        }

        fun setFloatingBubble(context: Context, enabled: Boolean) {
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_SET_FLOATING_BUBBLE
                putExtra(EXTRA_ENABLED, enabled)
            }
            safeStartForegroundService(context, intent, "setFloatingBubble($enabled)")
        }

        fun startSharedFileRecording(
            context: Context,
            fileUri: Uri,
            intentMime: String? = null,
            sharedText: String? = null,
            sharedSubject: String? = null,
        ) {
            val formattedPrefix = SharedContentResolver.formatSharedTextPrefix(sharedText, sharedSubject)
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_START_SHARED_RECORDING
                data = fileUri
                clipData = ClipData.newRawUri("shared_file", fileUri)
                if (!intentMime.isNullOrBlank()) {
                    putExtra(EXTRA_SHARED_MIME, intentMime)
                }
                if (!formattedPrefix.isNullOrBlank()) {
                    putExtra(EXTRA_SHARED_TEXT_PREFIX, formattedPrefix)
                }
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            safeStartForegroundService(context, intent, "startSharedFileRecording")
        }

        fun startSharedTextRecording(
            context: Context,
            sharedText: String?,
            sharedSubject: String? = null,
        ) {
            val formattedPrefix = SharedContentResolver.formatSharedTextPrefix(sharedText, sharedSubject)
                ?: return
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_START_SHARED_RECORDING
                putExtra(EXTRA_SHARED_TEXT_PREFIX, formattedPrefix)
            }
            safeStartForegroundService(context, intent, "startSharedTextRecording")
        }

        fun stopManualRecordingAndSend(context: Context) {
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_STOP_MANUAL_RECORDING_AND_SEND
            }
            safeStartForegroundService(context, intent, "stopManualRecordingAndSend")
        }

        fun cancelHandsFreeUtterance(context: Context): Boolean {
            val runningInstance = activeInstance
            if (runningInstance != null) {
                return runningInstance.cancelHandsFreeUtterance()
            }
            if (!VoxLoopStateBus.state.value.serviceRunning) {
                return false
            }
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_CANCEL_HANDS_FREE
            }
            safeStartForegroundService(context, intent, "cancelHandsFreeUtterance")
            return true
        }

        fun stopTtsPlayback(context: Context, clearQueue: Boolean = true): Boolean {
            val runningInstance = activeInstance
            if (runningInstance != null) {
                return runningInstance.stopTtsPlayback(clearQueue = clearQueue)
            }
            if (!VoxLoopStateBus.state.value.serviceRunning) {
                return false
            }
            val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                action = ACTION_STOP_TTS
                putExtra(EXTRA_CLEAR_QUEUE, clearQueue)
            }
            safeStartForegroundService(context, intent, "stopTtsPlayback")
            return true
        }

        fun selectLiveTargetOverride(context: Context, peer: String): Boolean {
            val runningInstance = activeInstance ?: return false
            return runningInstance.selectLiveTargetOverride(peer)
        }

        fun setPinnedTarget(
            context: Context,
            peer: String,
            label: String,
            source: String? = null,
        ): Boolean {
            val trimmedPeer = peer.trim()
            if (trimmedPeer.isEmpty()) return false
            val resolvedLabel = label.trim().ifEmpty { trimmedPeer }
            val resolvedSource = source?.trim()?.takeIf { it.isNotEmpty() }

            val runningInstance = activeInstance
            if (runningInstance != null) {
                return runningInstance.setPinnedTarget(trimmedPeer, resolvedLabel, resolvedSource)
            }

            VoxLoopPrefs(context).savePinnedTarget(trimmedPeer, resolvedLabel, resolvedSource)
            VoxLoopStateBus.update { st ->
                st.copy(
                    pinnedPeer = trimmedPeer,
                    pinnedLabel = resolvedLabel,
                    pinnedSource = resolvedSource,
                )
            }
            if (VoxLoopStateBus.state.value.serviceRunning) {
                val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_SET_PINNED_TARGET
                    putExtra(EXTRA_PINNED_PEER, trimmedPeer)
                    putExtra(EXTRA_PINNED_LABEL, resolvedLabel)
                    if (resolvedSource != null) {
                        putExtra(EXTRA_PINNED_SOURCE, resolvedSource)
                    }
                }
                safeStartForegroundService(context, intent, "setPinnedTarget")
            }
            return true
        }

        fun clearPinnedTarget(context: Context): Boolean {
            val runningInstance = activeInstance
            if (runningInstance != null) {
                return runningInstance.clearPinnedTarget()
            }

            VoxLoopPrefs(context).clearPinnedTarget()
            VoxLoopStateBus.update { st ->
                st.copy(
                    pinnedPeer = null,
                    pinnedLabel = null,
                    pinnedSource = null,
                )
            }
            if (VoxLoopStateBus.state.value.serviceRunning) {
                val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_CLEAR_PINNED_TARGET
                }
                safeStartForegroundService(context, intent, "clearPinnedTarget")
            }
            return true
        }

        fun onLiveTargetPreviewSettingChanged(context: Context, enabled: Boolean) {
            activeInstance?.onLiveTargetPreviewSettingChanged(enabled)
        }

        fun onBargeInModeChanged(context: Context, mode: String) {
            val normalized = VoxLoopPrefs.normalizeBargeInMode(mode)
            val runningInstance = activeInstance
            if (runningInstance != null) {
                runningInstance.syncBargeInConfig(modeOverride = normalized)
                return
            }
            if (VoxLoopStateBus.state.value.serviceRunning) {
                val intent = Intent(context, VoxLoopForegroundService::class.java).apply {
                    action = ACTION_START
                }
                safeStartForegroundService(context, intent, "onBargeInModeChanged($normalized)")
            }
        }

        private fun safeStartForegroundService(context: Context, intent: Intent, reason: String) {
            try {
                ContextCompat.startForegroundService(context, intent)
            } catch (err: Exception) {
                if (err is IllegalStateException || err is SecurityException) {
                    Log.w(TAG, "startForegroundService blocked ($reason); attempting startService fallback", err)
                    runCatching { context.startService(intent) }
                        .onFailure { fallbackErr ->
                            Log.w(TAG, "startService fallback also blocked ($reason)", fallbackErr)
                        }
                } else {
                    throw err
                }
            }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, VoxLoopForegroundService::class.java))
        }
    }
}
