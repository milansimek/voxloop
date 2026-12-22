package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VoxLoopStateBusTest {

    @Test
    fun compactBarLabelReportsReconnectingMicWhenAlwaysListeningIsIdle() {
        val reconnecting = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.IDLE,
        )
        assertEquals("Reconnecting mic…", reconnecting.compactBarLabel())

        val listening = reconnecting.copy(vadPhase = VadPhase.LISTENING)
        assertEquals("Always Listening", listening.compactBarLabel())

        val echoGated = reconnecting.copy(vadPhase = VadPhase.ECHO_GATED)
        assertEquals("Always Listening", echoGated.compactBarLabel())

        val speaking = reconnecting.copy(vadPhase = VadPhase.SPEAKING)
        assertEquals("Speaking…", speaking.compactBarLabel())
    }

    @Test
    fun compactBarLabelReportsWebMicActiveWhenPausedForWebView() {
        val pausedForWeb = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            webMicActive = true,
            vadPhase = VadPhase.IDLE,
        )
        assertEquals("Web mic active", pausedForWeb.compactBarLabel())
        assertEquals(
            "Hands-free paused while web microphone is active",
            pausedForWeb.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )

        // TTS and transcribing still take precedence over idle/web mic.
        assertEquals("Agent Speaking", pausedForWeb.copy(isPlayingTts = true).compactBarLabel())
        assertEquals("Sending…", pausedForWeb.copy(transcribing = true).compactBarLabel())
    }

    @Test
    fun compactBarSubtitleDisplaysVoiceLockRejectionEvenWhenTranscriptIsBlank() {
        val rejected = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.LISTENING,
            lastTranscript = "",
            lastRouteLabel = "Voice Lock ignored clip (0.48)",
        )
        assertEquals(
            "Voice Lock ignored clip (0.48)",
            rejected.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )

        // When both route label and transcript are present, keep combined format.
        val routed = rejected.copy(
            lastTranscript = "run tests",
            lastRouteLabel = "Sent to Worker",
        )
        assertEquals(
            "Sent to Worker: \"run tests\"",
            routed.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )

        // Errors remain visible ahead of previous route labels.
        val withError = rejected.copy(error = "Microphone interrupted; reconnecting…")
        assertEquals(
            "Microphone interrupted; reconnecting…",
            withError.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
    }

    @Test
    fun compactBarSubtitleShowsReconnectingFallbackWhenIdleWithoutRouteLabel() {
        val idleRecovering = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.IDLE,
        )
        assertEquals(
            "Reconnecting hands-free microphone…",
            idleRecovering.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
    }

    @Test
    fun compactBarAndNotificationSurfaceMicForegroundBlockedClearly() {
        val blocked = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            micForegroundBlocked = true,
            vadPhase = VadPhase.IDLE,
        )
        assertEquals("Tap to restore mic", blocked.compactBarLabel())
        assertEquals(
            VoxLoopServiceState.MIC_FOREGROUND_BLOCKED_ERROR,
            blocked.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
        assertEquals("Open VoxLoop to restore background mic", blocked.statusSummary())

        val blockedWithExplicitError = blocked.copy(
            error = "Open VoxLoop once to restore background mic",
        )
        assertEquals(
            "Open VoxLoop once to restore background mic",
            blockedWithExplicitError.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
    }

    @Test
    fun stateBusUpdateIsAtomicAcrossConcurrentWriters() {
        VoxLoopStateBus.reset()
        val threads = (1..4).map {
            Thread {
                repeat(250) {
                    VoxLoopStateBus.update { st -> st.copy(unreadCount = st.unreadCount + 1) }
                }
            }
        }
        threads.forEach { it.start() }
        threads.forEach { it.join(5_000L) }
        assertEquals(1_000, VoxLoopStateBus.state.value.unreadCount)
        VoxLoopStateBus.reset()
    }

    @Test
    fun chatSwitchRequestsTrackMonotonicSeqAndConsumeCleanly() {
        VoxLoopStateBus.reset()
        assertNull(VoxLoopStateBus.chatSwitchRequests.value)
        assertNull(VoxLoopStateBus.emitChatSwitch("   ", "Blank"))
        assertNull(VoxLoopStateBus.chatSwitchRequests.value)

        val first = VoxLoopStateBus.emitChatSwitch("peer-scotty", "Scotty")
        assertNotNull(first)
        assertEquals("peer-scotty", first!!.peer)
        assertEquals("Scotty", first.label)
        assertEquals(first, VoxLoopStateBus.chatSwitchRequests.value)

        // Repeated switch to same peer gets a higher seq so collectors always see it.
        val second = VoxLoopStateBus.emitChatSwitch("peer-scotty", "")
        assertNotNull(second)
        assertTrue(second!!.seq > first.seq)
        assertEquals("peer-scotty", second.label)
        assertEquals(second, VoxLoopStateBus.chatSwitchRequests.value)

        // Consuming an older seq does not drop the newer pending request.
        VoxLoopStateBus.consumeChatSwitch(first.seq)
        assertEquals(second, VoxLoopStateBus.chatSwitchRequests.value)

        // Consuming the active seq clears the pending request.
        VoxLoopStateBus.consumeChatSwitch(second.seq)
        assertNull(VoxLoopStateBus.chatSwitchRequests.value)
        VoxLoopStateBus.reset()
    }

    @Test
    fun playbackRateUpdatesSanitizeAndResetCleanly() {
        VoxLoopStateBus.reset()
        assertNull(VoxLoopStateBus.playbackRate.value)

        assertEquals(1.5f, VoxLoopStateBus.setPlaybackRate(1.5f), 0.0001f)
        assertEquals(1.5f, VoxLoopStateBus.playbackRate.value!!, 0.0001f)

        assertEquals(0.5f, VoxLoopStateBus.setPlaybackRate(0.2f), 0.0001f)
        assertEquals(0.5f, VoxLoopStateBus.playbackRate.value!!, 0.0001f)

        assertEquals(2.5f, VoxLoopStateBus.setPlaybackRate(4.0f), 0.0001f)
        assertEquals(2.5f, VoxLoopStateBus.playbackRate.value!!, 0.0001f)

        assertEquals(1.0f, VoxLoopStateBus.setPlaybackRate(Float.NaN), 0.0001f)
        assertEquals(1.0f, VoxLoopStateBus.playbackRate.value!!, 0.0001f)

        VoxLoopStateBus.reset()
        assertNull(VoxLoopStateBus.playbackRate.value)
    }

    @Test
    fun nativeBridgeSnapshotSerializesContractFieldsAndIgnoresMicLevelJitter() {
        val base = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.SPEAKING,
            micLevel = 0.25f,
            transcribing = false,
            manualRecording = false,
            isPlayingTts = true,
            playingMessageId = "msg-42",
        )

        val snap1 = base.toNativeBridgeSnapshot()
        val snap2 = base.copy(micLevel = 0.91f).toNativeBridgeSnapshot()
        assertEquals("Mic level changes must not change native state snapshot", snap1, snap2)

        val json = org.json.JSONObject(snap1.toJsonString())
        assertEquals(true, json.getBoolean("isAlwaysListening"))
        assertEquals("SPEAKING", json.getString("vadPhase"))
        assertEquals(false, json.getBoolean("transcribing"))
        assertEquals(false, json.getBoolean("manualRecording"))
        assertEquals(true, json.getBoolean("isTtsPlaying"))
        assertEquals("msg-42", json.getString("playingMessageId"))

        // When TTS stops, playingMessageId must serialize as explicit JSON null.
        val stoppedTtsJson = org.json.JSONObject(
            base.copy(isPlayingTts = false, playingMessageId = "stale-id").toNativeBridgeSnapshot().toJsonString(),
        )
        assertTrue(stoppedTtsJson.has("playingMessageId"))
        assertTrue(stoppedTtsJson.isNull("playingMessageId"))

        // When web mic pauses hands-free listening, wire vadPhase reports PAUSED.
        val pausedSnap = base.copy(webMicActive = true, vadPhase = VadPhase.IDLE).toNativeBridgeSnapshot()
        assertEquals("PAUSED", pausedSnap.vadPhase)
    }
}
