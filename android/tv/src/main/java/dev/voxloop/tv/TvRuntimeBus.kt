package dev.voxloop.tv

import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow

data class ConnectionStatus(
    val state: ConnectionState = ConnectionState.IDLE,
    val detail: String = "Standby",
)

object TvRuntimeBus {
    private val lock = Any()

    private val _connectionStatus = MutableStateFlow(ConnectionStatus())
    val connectionStatus: StateFlow<ConnectionStatus> = _connectionStatus.asStateFlow()

    private val _events = MutableSharedFlow<TvEvent>(
        replay = 0,
        extraBufferCapacity = 64,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    val events: SharedFlow<TvEvent> = _events.asSharedFlow()

    @Volatile
    private var _isActivityForeground: Boolean = false
    val isActivityForeground: Boolean
        get() = _isActivityForeground

    private var pendingOpenUrl: TvEvent.OpenUrl? = null
    private var pendingHome: Boolean = false

    fun updateConnectionStatus(state: ConnectionState, detail: String) {
        _connectionStatus.value = ConnectionStatus(state, detail)
    }

    fun setActivityForeground(foreground: Boolean) {
        synchronized(lock) {
            _isActivityForeground = foreground
        }
    }

    /**
     * Dispatches an incoming SSE event from [TvBackgroundService].
     *
     * When [TvMainActivity] is foreground, emits live to [events] and returns `false`.
     * When backgrounded, buffers wake-worthy events (`open_url` and `home`) so they are
     * never dropped during activity startup and returns `true` to signal that the service
     * should bring [TvMainActivity] to the foreground.
     */
    fun dispatchIncomingEvent(event: TvEvent): Boolean {
        synchronized(lock) {
            if (_isActivityForeground) {
                _events.tryEmit(event)
                return false
            }
            return when (event) {
                is TvEvent.OpenUrl -> {
                    pendingOpenUrl = event
                    pendingHome = false
                    true
                }

                is TvEvent.BrowserAction -> {
                    if (event.action == "home") {
                        pendingHome = true
                        pendingOpenUrl = null
                        true
                    } else {
                        false
                    }
                }
            }
        }
    }

    fun consumePendingOpenUrl(): TvEvent.OpenUrl? {
        synchronized(lock) {
            val pending = pendingOpenUrl
            pendingOpenUrl = null
            return pending
        }
    }

    fun consumePendingHome(): Boolean {
        synchronized(lock) {
            val pending = pendingHome
            pendingHome = false
            return pending
        }
    }

    internal fun resetForTests() {
        synchronized(lock) {
            _isActivityForeground = false
            pendingOpenUrl = null
            pendingHome = false
            _connectionStatus.value = ConnectionStatus()
        }
    }
}
