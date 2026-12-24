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

    @Test
    fun nativeBridgeSnapshotSerializesLiveTargetFieldsIncludingNullAndLockedStates() {
        val emptySnap = VoxLoopServiceState().toNativeBridgeSnapshot()
        val emptyJson = org.json.JSONObject(emptySnap.toJsonString())
        assertTrue(emptyJson.has("liveTargetPeer"))
        assertTrue(emptyJson.isNull("liveTargetPeer"))
        assertTrue(emptyJson.has("liveTargetLabel"))
        assertTrue(emptyJson.isNull("liveTargetLabel"))
        assertEquals(false, emptyJson.getBoolean("liveTargetLocked"))

        // Predicted (unlocked) live target
        val predicted = VoxLoopServiceState(
            alwaysListening = true,
            vadPhase = VadPhase.SPEAKING,
            liveTargetPeer = "peer-scotty",
            liveTargetLabel = "Scotty",
            liveTargetLocked = false,
        ).toNativeBridgeSnapshot()
        val predictedJson = org.json.JSONObject(predicted.toJsonString())
        assertEquals("peer-scotty", predictedJson.getString("liveTargetPeer"))
        assertEquals("Scotty", predictedJson.getString("liveTargetLabel"))
        assertEquals(false, predictedJson.getBoolean("liveTargetLocked"))

        // Locked manual override
        val locked = VoxLoopServiceState(
            manualRecording = true,
            liveTargetPeer = "peer-ops",
            liveTargetLabel = "Ops Cluster",
            liveTargetLocked = true,
        ).toNativeBridgeSnapshot()
        val lockedJson = org.json.JSONObject(locked.toJsonString())
        assertEquals("peer-ops", lockedJson.getString("liveTargetPeer"))
        assertEquals("Ops Cluster", lockedJson.getString("liveTargetLabel"))
        assertEquals(true, lockedJson.getBoolean("liveTargetLocked"))

        // liveTargetLocked coerces to false when liveTargetPeer is blank/null
        val orphanLock = VoxLoopServiceState(
            liveTargetPeer = "  ",
            liveTargetLabel = null,
            liveTargetLocked = true,
        ).toNativeBridgeSnapshot()
        assertNull(orphanLock.liveTargetPeer)
        assertEquals(false, orphanLock.liveTargetLocked)
    }

    @Test
    fun computeQuickPickSessionsCapsAtThreeDeduplicatesAndGuaranteesActiveTarget() {
        val sessions = listOf(
            CachedSessionInfo(
                peer = "peer-1",
                source = "agent-bus",
                nickname = "Scotty",
                title = "Ops Helper",
                listening = true,
                lastSeenAtMs = 5_000L,
            ),
            // Duplicate peer-1 with older timestamp and non-listening should be deduplicated
            CachedSessionInfo(
                peer = "peer-1",
                source = "voxloop",
                nickname = "Stale Scotty",
                listening = false,
                lastSeenAtMs = 1_000L,
            ),
            CachedSessionInfo(
                peer = "peer-2",
                source = "agent-bus",
                title = "Growth Dashboard Analytics Panel",
                project = "growth",
                listening = true,
                lastSeenAtMs = 4_000L,
            ),
            CachedSessionInfo(
                peer = "peer-3",
                source = "voxloop",
                project = "voxloop-cli",
                listening = true,
                lastSeenAtMs = 3_000L,
            ),
            CachedSessionInfo(
                peer = "peer-4",
                source = "agent-bus",
                nickname = "ArchiveBot",
                listening = false,
                lastSeenAtMs = 500L,
            ),
        )

        // When activePeer is the oldest non-listening session, it is still guaranteed included + top 2 listening.
        val withOldActive = computeQuickPickSessions(sessions, activePeer = "peer-4", limit = 3)
        assertEquals(3, withOldActive.size)
        assertEquals(listOf("peer-4", "peer-1", "peer-2"), withOldActive.map { it.peer })
        assertEquals("ArchiveBot", withOldActive[0].label)
        assertEquals("Scotty", withOldActive[1].label)
        assertEquals("agent-bus", withOldActive[1].source)
        // Long title trimmed cleanly to <= 16 chars with ellipsis
        assertTrue(withOldActive[2].label.length <= 16)
        assertTrue(withOldActive[2].label.endsWith("…"))

        // When activePeer is not yet in cached sessions, it is still guaranteed included using activeLabel.
        val withExternalActive = computeQuickPickSessions(
            sessions = sessions,
            activePeer = "peer-fresh",
            limit = 3,
            activeLabel = "Fresh Agent",
            activeSource = "voxloop",
        )
        assertEquals(3, withExternalActive.size)
        assertEquals("peer-fresh", withExternalActive[0].peer)
        assertEquals("Fresh Agent", withExternalActive[0].label)
        assertEquals("voxloop", withExternalActive[0].source)
        assertEquals(listOf("peer-fresh", "peer-1", "peer-2"), withExternalActive.map { it.peer })

        // When activePeer is null, returns top 3 listening sessions in recency order.
        val noActive = computeQuickPickSessions(sessions, activePeer = null, limit = 3)
        assertEquals(listOf("peer-1", "peer-2", "peer-3"), noActive.map { it.peer })
        assertEquals("voxloop-cli", noActive[2].label)
    }

    @Test
    fun computeQuickPickSessionsPrioritizesRecentInteractionsOverFreshHeartbeatsAndMidTurnStatus() {
        val sessions = listOf(
            // Idle listening sessions with very fresh heartbeat polls but no communication
            CachedSessionInfo(
                peer = "peer-idle-1",
                source = "agent-bus",
                nickname = "IdleOne",
                listening = true,
                lastSeenAtMs = 99_000L,
                lastInteractionAtMs = 0L,
            ),
            CachedSessionInfo(
                peer = "peer-idle-2",
                source = "agent-bus",
                nickname = "IdleTwo",
                listening = true,
                lastSeenAtMs = 98_000L,
                lastInteractionAtMs = 0L,
            ),
            // Recently communicated session currently mid-turn (listening = false)
            CachedSessionInfo(
                peer = "peer-busy",
                source = "agent-bus",
                nickname = "Builder",
                listening = false,
                lastSeenAtMs = 10_000L,
                lastInteractionAtMs = 50_000L,
            ),
            // Most recently communicated session
            CachedSessionInfo(
                peer = "peer-recent",
                source = "voxloop",
                nickname = "Planner",
                listening = true,
                lastSeenAtMs = 20_000L,
                lastInteractionAtMs = 60_000L,
            ),
            // Older communicated session
            CachedSessionInfo(
                peer = "peer-older",
                source = "agent-bus",
                nickname = "Reviewer",
                listening = true,
                lastSeenAtMs = 30_000L,
                lastInteractionAtMs = 40_000L,
            ),
        )

        val picks = computeQuickPickSessions(sessions, activePeer = null, limit = 3)
        assertEquals(listOf("peer-recent", "peer-busy", "peer-older"), picks.map { it.peer })
        assertEquals(listOf("Planner", "Builder", "Reviewer"), picks.map { it.label })
    }

    @Test
    fun computeQuickPickSessionsPreservesOrderWhenActivePeerInTopThreeAndPromotesWhenOutside() {
        val sessions = listOf(
            CachedSessionInfo(
                peer = "peer-a",
                source = "agent-bus",
                nickname = "Alpha",
                listening = true,
                lastSeenAtMs = 10_000L,
                lastInteractionAtMs = 30_000L,
            ),
            CachedSessionInfo(
                peer = "peer-b",
                source = "agent-bus",
                nickname = "Beta",
                listening = true,
                lastSeenAtMs = 10_000L,
                lastInteractionAtMs = 20_000L,
            ),
            CachedSessionInfo(
                peer = "peer-c",
                source = "agent-bus",
                nickname = "Gamma",
                listening = true,
                lastSeenAtMs = 10_000L,
                lastInteractionAtMs = 10_000L,
            ),
            CachedSessionInfo(
                peer = "peer-d",
                source = "voxloop",
                nickname = "Delta",
                listening = true,
                lastSeenAtMs = 50_000L,
                lastInteractionAtMs = 0L,
            ),
        )

        // Active peer already in top 3 (index 1) must keep its exact position so chips don't jump.
        val activeInTop = computeQuickPickSessions(sessions, activePeer = "peer-b", limit = 3)
        assertEquals(listOf("peer-a", "peer-b", "peer-c"), activeInTop.map { it.peer })

        // Active peer outside top 3 is promoted to index 0 while trimming list to limit 3.
        val activeOutside = computeQuickPickSessions(sessions, activePeer = "peer-d", limit = 3)
        assertEquals(3, activeOutside.size)
        assertEquals(listOf("peer-d", "peer-a", "peer-b"), activeOutside.map { it.peer })
        assertEquals("Delta", activeOutside[0].label)
    }

    @Test
    fun computeQuickPickSessionsDeduplicatesPreservingHighestInteractionAndBestMetadata() {
        val sessions = listOf(
            CachedSessionInfo(
                peer = "peer-dup",
                source = "voxloop",
                nickname = "StaleMeta",
                listening = false,
                lastSeenAtMs = 1_000L,
                lastInteractionAtMs = 70_000L,
            ),
            CachedSessionInfo(
                peer = " peer-dup ",
                source = "agent-bus",
                nickname = "FreshMeta",
                listening = true,
                lastSeenAtMs = 5_000L,
                lastInteractionAtMs = 10_000L,
            ),
            CachedSessionInfo(
                peer = "peer-other",
                source = "agent-bus",
                nickname = "Other",
                listening = true,
                lastSeenAtMs = 9_000L,
                lastInteractionAtMs = 50_000L,
            ),
        )

        val picks = computeQuickPickSessions(sessions, activePeer = null, limit = 3)
        assertEquals(listOf("peer-dup", "peer-other"), picks.map { it.peer })
        assertEquals("FreshMeta", picks[0].label)
        assertEquals("agent-bus", picks[0].source)
    }

    @Test
    fun nativeBridgeSnapshotAndSummariesReflectPinnedSession() {
        val unpinnedJson = org.json.JSONObject(
            VoxLoopServiceState().toNativeBridgeSnapshot().toJsonString(),
        )
        assertTrue(unpinnedJson.has("pinnedPeer"))
        assertTrue(unpinnedJson.isNull("pinnedPeer"))
        assertTrue(unpinnedJson.has("pinnedLabel"))
        assertTrue(unpinnedJson.isNull("pinnedLabel"))
        assertTrue(unpinnedJson.has("pinnedSource"))
        assertTrue(unpinnedJson.isNull("pinnedSource"))

        val pinnedListening = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.LISTENING,
            stickyTargetLabel = "Other Agent",
            pinnedPeer = "peer-builder",
            pinnedLabel = "Builder",
            pinnedSource = "agent-bus",
        )
        val pinnedJson = org.json.JSONObject(
            pinnedListening.toNativeBridgeSnapshot().toJsonString(),
        )
        assertEquals("peer-builder", pinnedJson.getString("pinnedPeer"))
        assertEquals("Builder", pinnedJson.getString("pinnedLabel"))
        assertEquals("agent-bus", pinnedJson.getString("pinnedSource"))

        assertEquals("Listening · Pinned to Builder", pinnedListening.statusSummary())
        assertEquals(
            "Pinned to Builder · 3.0s silence",
            pinnedListening.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
        assertEquals(
            "Pinned to Builder…",
            pinnedListening.copy(vadPhase = VadPhase.SPEAKING)
                .compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
        assertEquals(
            "Pinned to Builder · Tap bar or bubble to send · Tap × to cancel",
            pinnedListening.copy(manualRecording = true)
                .compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )
        assertEquals(
            "Connected · Pinned to peer-builder",
            pinnedListening.copy(alwaysListening = false, pinnedLabel = null).statusSummary(),
        )
    }

    @Test
    fun ttsSpeakingLabelsAndBridgeSnapshotUsePlayingAgentLabelWithCleanFallback() {
        val base = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.ECHO_GATED,
            isPlayingTts = true,
            playingMessageId = "msg-99",
            playingAgentLabel = "  Claude Game  ",
        )

        assertEquals("Claude Game", base.activePlayingAgentLabel())
        assertEquals("Claude Game speaking", base.compactBarLabel())
        assertEquals("Claude Game speaking…", base.statusSummary())
        assertEquals(
            "Hands-free VAD active (3.0s silence)",
            base.compactBarSubtitle(isConfigured = true, silenceTimeoutMs = 3_000L),
        )

        val namedJson = org.json.JSONObject(base.toNativeBridgeSnapshot().toJsonString())
        assertEquals(true, namedJson.getBoolean("isTtsPlaying"))
        assertEquals("msg-99", namedJson.getString("playingMessageId"))
        assertEquals("Claude Game", namedJson.getString("playingAgentLabel"))

        // Null and blank playingAgentLabel fall back cleanly to generic labels and JSON null.
        val nullLabel = base.copy(playingAgentLabel = null)
        assertNull(nullLabel.activePlayingAgentLabel())
        assertEquals("Agent Speaking", nullLabel.compactBarLabel())
        assertEquals("Speaking agent message…", nullLabel.statusSummary())
        val nullJson = org.json.JSONObject(nullLabel.toNativeBridgeSnapshot().toJsonString())
        assertTrue(nullJson.has("playingAgentLabel"))
        assertTrue(nullJson.isNull("playingAgentLabel"))

        val blankLabel = base.copy(playingAgentLabel = "   ")
        assertNull(blankLabel.activePlayingAgentLabel())
        assertEquals("Agent Speaking", blankLabel.compactBarLabel())
        assertEquals("Speaking agent message…", blankLabel.statusSummary())
        val blankJson = org.json.JSONObject(blankLabel.toNativeBridgeSnapshot().toJsonString())
        assertTrue(blankJson.has("playingAgentLabel"))
        assertTrue(blankJson.isNull("playingAgentLabel"))

        // When TTS stops, stale playingAgentLabel is excluded from snapshot and active helper.
        val stopped = base.copy(isPlayingTts = false, playingAgentLabel = "Stale Agent")
        assertNull(stopped.activePlayingAgentLabel())
        val stoppedJson = org.json.JSONObject(stopped.toNativeBridgeSnapshot().toJsonString())
        assertEquals(false, stoppedJson.getBoolean("isTtsPlaying"))
        assertTrue(stoppedJson.has("playingAgentLabel"))
        assertTrue(stoppedJson.isNull("playingAgentLabel"))
    }
}
