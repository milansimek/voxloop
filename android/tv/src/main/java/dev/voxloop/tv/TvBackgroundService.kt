package dev.voxloop.tv

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class TvBackgroundService : Service() {

    private data class ActiveConfig(
        val serverUrl: String,
        val token: String,
        val deviceId: String,
        val deviceName: String,
    )

    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private lateinit var prefs: TvPrefs
    private lateinit var sseClient: TvSseClient
    private var activeConfig: ActiveConfig? = null
    private var connectivityManager: ConnectivityManager? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var networkReconnectJob: Job? = null

    override fun onCreate() {
        super.onCreate()
        prefs = TvPrefs(this)
        ensureNotificationChannel()
        startForegroundInternal(ConnectionState.IDLE, "Starting…")

        sseClient = TvSseClient(
            onStateChanged = { state, detail ->
                TvRuntimeBus.updateConnectionStatus(state, detail)
                updateNotification(state, detail)
            },
            onEvent = { event ->
                handleIncomingSseEvent(event)
            },
        )
        registerNetworkCallback()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSseAndSelf()
                return START_NOT_STICKY
            }

            ACTION_RECONFIGURE -> {
                if (!prefs.isConfigured) {
                    stopSseAndSelf()
                    return START_NOT_STICKY
                }
                val status = TvRuntimeBus.connectionStatus.value
                startForegroundInternal(status.state, status.detail)
                ensureSseRunning(forceRestart = true)
                return START_STICKY
            }

            else -> {
                if (!prefs.isConfigured) {
                    stopSseAndSelf()
                    return START_NOT_STICKY
                }
                val status = TvRuntimeBus.connectionStatus.value
                startForegroundInternal(status.state, status.detail)
                ensureSseRunning(forceRestart = false)
                return START_STICKY
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        unregisterNetworkCallback()
        networkReconnectJob?.cancel()
        networkReconnectJob = null
        activeConfig = null
        sseClient.shutdown()
        serviceScope.cancel()
        TvRuntimeBus.updateConnectionStatus(ConnectionState.IDLE, "Standby")
        super.onDestroy()
    }

    private fun registerNetworkCallback() {
        runCatching {
            val cm = getSystemService(ConnectivityManager::class.java) ?: return
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    serviceScope.launch {
                        if (activeConfig == null) return@launch
                        networkReconnectJob?.cancel()
                        networkReconnectJob = launch {
                            delay(NETWORK_RECOVERY_DELAY_MS)
                            if (activeConfig != null) {
                                sseClient.reconnectNowIfStale(force = false)
                            }
                        }
                    }
                }

                override fun onLost(network: Network) {
                    serviceScope.launch {
                        networkReconnectJob?.cancel()
                        networkReconnectJob = null
                    }
                }
            }
            cm.registerDefaultNetworkCallback(callback)
            connectivityManager = cm
            networkCallback = callback
        }
    }

    private fun unregisterNetworkCallback() {
        val callback = networkCallback ?: return
        networkCallback = null
        runCatching {
            connectivityManager?.unregisterNetworkCallback(callback)
        }
        connectivityManager = null
    }

    private fun ensureSseRunning(forceRestart: Boolean) {
        val desired = ActiveConfig(
            serverUrl = prefs.serverUrl,
            token = prefs.token,
            deviceId = prefs.deviceId,
            deviceName = prefs.deviceName,
        )
        if (!forceRestart && activeConfig == desired) {
            return
        }
        activeConfig = desired
        sseClient.start(
            scope = serviceScope,
            serverUrl = desired.serverUrl,
            token = desired.token,
            deviceId = desired.deviceId,
            deviceName = desired.deviceName,
        )
    }

    private fun stopSseAndSelf() {
        networkReconnectJob?.cancel()
        networkReconnectJob = null
        activeConfig = null
        sseClient.stop()
        TvRuntimeBus.updateConnectionStatus(ConnectionState.IDLE, "Standby")
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun handleIncomingSseEvent(event: TvEvent) {
        val shouldBringToFront = TvRuntimeBus.dispatchIncomingEvent(event)
        if (shouldBringToFront) {
            serviceScope.launch {
                bringActivityToFront(event)
            }
        }
    }

    private fun bringActivityToFront(event: TvEvent) {
        val launchIntent = Intent(this, TvMainActivity::class.java).apply {
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP or
                    Intent.FLAG_ACTIVITY_REORDER_TO_FRONT
            )
            when (event) {
                is TvEvent.OpenUrl -> {
                    putExtra(TvMainActivity.EXTRA_OPEN_URL, event.url)
                    putExtra(TvMainActivity.EXTRA_OPEN_LABEL, event.label)
                }

                is TvEvent.BrowserAction -> {
                    if (event.action == "home") {
                        putExtra(TvMainActivity.EXTRA_ACTION_HOME, true)
                    }
                }
            }
        }
        runCatching { startActivity(launchIntent) }
    }

    private fun ensureNotificationChannel() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val existing = manager.getNotificationChannel(CHANNEL_ID)
        if (existing != null) return
        val channel = NotificationChannel(
            CHANNEL_ID,
            CHANNEL_NAME,
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps VoxLoop TV listening for remote links and controls"
            setShowBadge(false)
            enableLights(false)
            enableVibration(false)
            setSound(null, null)
        }
        manager.createNotificationChannel(channel)
    }

    private fun startForegroundInternal(state: ConnectionState, detail: String) {
        val notification = buildNotification(state, detail)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun updateNotification(state: ConnectionState, detail: String) {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        runCatching {
            manager.notify(NOTIFICATION_ID, buildNotification(state, detail))
        }
    }

    private fun buildNotification(state: ConnectionState, detail: String): Notification {
        val deviceName = prefs.deviceName
        val statusText = when (state) {
            ConnectionState.CONNECTED -> "Connected · $deviceName"
            ConnectionState.CONNECTING -> "Connecting · $deviceName"
            ConnectionState.RECONNECTING -> "Reconnecting · $deviceName"
            ConnectionState.ERROR -> "${detail.ifBlank { "Error" }} · $deviceName"
            ConnectionState.IDLE -> "Standby · $deviceName"
        }

        val openIntent = Intent(this, TvMainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
        }
        val contentPendingIntent = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_launcher_monochrome)
            .setContentTitle(CHANNEL_NAME)
            .setContentText(statusText)
            .setOngoing(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(contentPendingIntent)
            .build()
    }

    companion object {
        const val ACTION_START = "dev.voxloop.tv.action.START"
        const val ACTION_RECONFIGURE = "dev.voxloop.tv.action.RECONFIGURE"
        const val ACTION_STOP = "dev.voxloop.tv.action.STOP"

        private const val CHANNEL_ID = "voxloop_tv_receiver"
        private const val CHANNEL_NAME = "VoxLoop TV Receiver"
        private const val NOTIFICATION_ID = 1001
        private const val NETWORK_RECOVERY_DELAY_MS = 1_000L

        fun start(context: Context) {
            val appContext = context.applicationContext
            if (!TvPrefs(appContext).isConfigured) return
            val intent = Intent(appContext, TvBackgroundService::class.java).apply {
                action = ACTION_START
            }
            runCatching {
                ContextCompat.startForegroundService(appContext, intent)
            }
        }

        fun reconfigure(context: Context) {
            val appContext = context.applicationContext
            if (!TvPrefs(appContext).isConfigured) {
                stop(appContext)
                return
            }
            val intent = Intent(appContext, TvBackgroundService::class.java).apply {
                action = ACTION_RECONFIGURE
            }
            runCatching {
                ContextCompat.startForegroundService(appContext, intent)
            }
        }

        fun stop(context: Context) {
            val appContext = context.applicationContext
            runCatching {
                appContext.stopService(Intent(appContext, TvBackgroundService::class.java))
            }
        }
    }
}
