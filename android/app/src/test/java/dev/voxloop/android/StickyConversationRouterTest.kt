package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StickyConversationRouterTest {

    private companion object {
        const val WALL_BASE_MS = 1_750_000_000_000L
    }

    private fun match(
        peer: String,
        displayName: String = peer,
        source: String = "agent-bus",
        cleanedBody: String = "do the thing",
        explicitAddress: Boolean = false,
    ) = DispatchMatchResult(
        peer = peer,
        source = source,
        displayName = displayName,
        cleanedBody = cleanedBody,
        explicitAddress = explicitAddress,
    )

    private fun waiting(
        id: String,
        mode: String,
        peer: String,
        label: String = peer,
        createdAtMs: Long = WALL_BASE_MS + 1_000L,
        receivedAtElapsedMs: Long = 1_000L,
    ) = TrackedWaitingMessage(
        id = id,
        mode = mode,
        agentPeer = peer,
        displayLabel = label,
        createdAtMs = createdAtMs,
        receivedAtElapsedMs = receivedAtElapsedMs,
    )

    private fun session(
        peer: String,
        nickname: String? = null,
        title: String? = null,
        project: String? = null,
        source: String = "voxloop",
        listening: Boolean = true,
    ) = CachedSessionInfo(
        peer = peer,
        source = source,
        nickname = nickname,
        title = title,
        project = project,
        listening = listening,
        lastSeenAtMs = WALL_BASE_MS,
    )

    @Test
    fun stickyTtlStaysActiveAtFourMinutesAndExpiresAfterFiveMinutes() {
        val router = StickyConversationRouter()

        // Initial explicit turn locks onto Codex.
        val first = router.resolve(
            transcript = "Codex, run the unit tests",
            match = match(peer = "codex-1", displayName = "Codex", cleanedBody = "run the unit tests", explicitAddress = true),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = 10_000L,
            atWallMs = WALL_BASE_MS + 10_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", first.peer)
        assertFalse(first.viaSticky)
        router.recordRoutedTarget(first.peer, first.source, first.label, nowMs = 10_000L)

        // 4 minutes (240s) later: still locked onto Codex instead of default catch-all.
        val atFourMinutes = 10_000L + 240_000L
        val followUp = router.resolve(
            transcript = "And also check the integration suite",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "And also check the integration suite", explicitAddress = false),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = atFourMinutes,
            atWallMs = WALL_BASE_MS + atFourMinutes,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", followUp.peer)
        assertEquals("agent-bus", followUp.source)
        assertEquals("Codex", followUp.label)
        assertEquals("And also check the integration suite", followUp.text)
        assertTrue(followUp.viaSticky)

        // 5m + 1s after set: expired, falls back to server default match.
        val atFiveMinOneSec = 10_000L + 301_000L
        assertNull(router.activeTarget(atFiveMinOneSec))
        val afterExpiry = router.resolve(
            transcript = "What is on my schedule?",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "What is on my schedule?", explicitAddress = false),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = atFiveMinOneSec,
            atWallMs = WALL_BASE_MS + atFiveMinOneSec,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("default-agent", afterExpiry.peer)
        assertFalse(afterExpiry.viaSticky)
        assertTrue(router.clearIfExpired(atFiveMinOneSec))
        assertNull(router.lastAddressedPeer)
    }

    @Test
    fun activeStickyEvaluatedAtRecordingStartSurvivesLongSpeechUtterance() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "game-agent", source = "voxloop", label = "Game Agent", nowMs = 10_000L)

        // User starts speaking at 4m45s (285s after last turn) and speaks for 65s + 3s STT (finishes at 353s).
        val recordingStartedElapsedMs = 10_000L + 285_000L
        val recordingStartedWallMs = WALL_BASE_MS + recordingStartedElapsedMs
        val postSttElapsedMs = recordingStartedElapsedMs + 68_000L

        // At post-STT time sticky would have expired, but at recording start it is still active.
        assertNull(router.activeTarget(postSttElapsedMs))
        assertEquals("game-agent", router.activeTarget(recordingStartedElapsedMs)?.peer)

        val decision = router.resolve(
            transcript = "Make the ferns sway gently in the breeze near the forest edge",
            match = match(peer = "default-agent", displayName = "Default", explicitAddress = false),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = recordingStartedElapsedMs,
            atWallMs = recordingStartedWallMs,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("game-agent", decision.peer)
        assertTrue(decision.viaSticky)
    }

    @Test
    fun stale48MinuteNotifyNeverHijacksUnaddressedSpeechWhenStickyIsNull() {
        val router = StickyConversationRouter()
        val atElapsedMs = 3_000_000L
        val atWallMs = WALL_BASE_MS + 3_000_000L
        val fortyEightMinMs = 48L * 60_000L

        val staleNotify = waiting(
            id = "n-stale",
            mode = "notify",
            peer = "rig-agent",
            label = "Rig Agent",
            createdAtMs = atWallMs - fortyEightMinMs,
            receivedAtElapsedMs = atElapsedMs - fortyEightMinMs,
        )

        assertFalse(StickyConversationRouter.isNotifyFresh(staleNotify, atElapsedMs, atWallMs))
        assertNull(
            StickyConversationRouter.eligibleFreshNotifyForMatcher(
                latestAsk = null,
                latestNotify = staleNotify,
                sticky = null,
                atElapsedMs = atElapsedMs,
                atWallMs = atWallMs,
            ),
        )

        val decision = router.resolve(
            transcript = "Check the shader build",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "Check the shader build", explicitAddress = false),
            latestAsk = null,
            latestNotify = staleNotify,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("default-agent", decision.peer)
        assertFalse(decision.viaSticky)
    }

    @Test
    fun reconnectedSseSnapshotOldNotifyIsNotFreshAndNeverHijacks() {
        val router = StickyConversationRouter()
        val atElapsedMs = 50_000L
        val atWallMs = WALL_BASE_MS + 3_000_000L
        val fortyEightMinMs = 48L * 60_000L

        // Arrived locally only 2 seconds ago via SSE reconnect snapshot, but created 48 minutes ago.
        val reconnectedStaleNotify = waiting(
            id = "n-reconnected-old",
            mode = "notify",
            peer = "rig-agent",
            label = "Rig Agent",
            createdAtMs = atWallMs - fortyEightMinMs,
            receivedAtElapsedMs = atElapsedMs - 2_000L,
        )

        assertFalse(StickyConversationRouter.isNotifyFresh(reconnectedStaleNotify, atElapsedMs, atWallMs))

        // With sticky == null, falls through to server default match.
        val noStickyDecision = router.resolve(
            transcript = "Run the lint check",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "Run the lint check", explicitAddress = false),
            latestAsk = null,
            latestNotify = reconnectedStaleNotify,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("default-agent", noStickyDecision.peer)
        assertFalse(noStickyDecision.viaSticky)

        // Even with sticky set earlier than the reconnect receipt time, old createdAtMs must NOT hijack.
        router.recordRoutedTarget(peer = "game-agent", source = "voxloop", label = "Game Agent", nowMs = atElapsedMs - 10_000L)
        val withStickyDecision = router.resolve(
            transcript = "Adjust the lighting slightly",
            match = match(peer = "default-agent", displayName = "Default", explicitAddress = false),
            latestAsk = null,
            latestNotify = reconnectedStaleNotify,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("game-agent", withStickyDecision.peer)
        assertTrue(withStickyDecision.viaSticky)
    }

    @Test
    fun explicitAddressImmediatelySwitchesStickyTargetEvenWithinWindow() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val switched = router.resolve(
            transcript = "Nova, check staging logs",
            match = match(peer = "nova-2", displayName = "Nova", source = "voxloop", cleanedBody = "check staging logs", explicitAddress = true),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = 20_000L,
            atWallMs = WALL_BASE_MS + 20_000L,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("nova-2", switched.peer)
        assertEquals("voxloop", switched.source)
        assertEquals("check staging logs", switched.text)
        assertFalse(switched.viaSticky)

        router.recordRoutedTarget(switched.peer, switched.source, switched.label, nowMs = 20_000L)
        assertEquals("nova-2", router.lastAddressedPeer)
        assertEquals("Nova", router.lastAddressedLabel)
    }

    @Test
    fun activeWaitingAskOverridesStickyLockUnlessUserExplicitlyNamesAnotherAgent() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val ask = waiting(id = "ask-1", mode = "ask", peer = "claude-3", label = "Claude")

        // Non-explicit answer replies to the waiting ask.
        val reply = router.resolve(
            transcript = "Yes, ship it",
            match = match(peer = "default-agent", displayName = "Default", explicitAddress = false),
            latestAsk = ask,
            latestNotify = null,
            atElapsedMs = 18_000L,
            atWallMs = WALL_BASE_MS + 18_000L,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("ask-1", reply.message.id)
        assertEquals("Claude", reply.label)
        assertEquals("Yes, ship it", reply.text)

        // Explicit address to a different agent switches directly without consuming the waiting ask.
        val override = router.resolve(
            transcript = "Codex, pause the build first",
            match = match(peer = "codex-1", displayName = "Codex", cleanedBody = "pause the build first", explicitAddress = true),
            latestAsk = ask,
            latestNotify = null,
            atElapsedMs = 19_000L,
            atWallMs = WALL_BASE_MS + 19_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", override.peer)
        assertEquals("pause the build first", override.text)
    }

    @Test
    fun brandNewFreshNotifyAfterStickyTakesPriorityWhileOlderOrStaleNotifyDoesNotHijack() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        // Notify from another peer that arrived BEFORE sticky was set: stays on sticky.
        val olderOtherNotify = waiting(
            id = "n-older",
            mode = "notify",
            peer = "deploy-bot",
            label = "Deploy Bot",
            createdAtMs = WALL_BASE_MS + 5_000L,
            receivedAtElapsedMs = 5_000L,
        )
        val keptStickyOverOlder = router.resolve(
            transcript = "Add a regression test for that too",
            match = null,
            latestAsk = null,
            latestNotify = olderOtherNotify,
            atElapsedMs = 20_000L,
            atWallMs = WALL_BASE_MS + 20_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", keptStickyOverOlder.peer)
        assertTrue(keptStickyOverOlder.viaSticky)
        assertNull(
            StickyConversationRouter.eligibleFreshNotifyForMatcher(
                latestAsk = null,
                latestNotify = olderOtherNotify,
                sticky = router.activeTarget(20_000L),
                atElapsedMs = 20_000L,
                atWallMs = WALL_BASE_MS + 20_000L,
            ),
        )

        // Brand-new fresh notify from another peer AFTER sticky was set (within 60s): takes priority.
        val freshNewOtherNotify = waiting(
            id = "n-brand-new",
            mode = "notify",
            peer = "deploy-bot",
            label = "Deploy Bot",
            createdAtMs = WALL_BASE_MS + 25_000L,
            receivedAtElapsedMs = 25_000L,
        )
        val repliedToFresh = router.resolve(
            transcript = "Go ahead and roll it out",
            match = null,
            latestAsk = null,
            latestNotify = freshNewOtherNotify,
            atElapsedMs = 40_000L,
            atWallMs = WALL_BASE_MS + 40_000L,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("n-brand-new", repliedToFresh.message.id)
        assertEquals("Deploy Bot", repliedToFresh.label)
        assertEquals(
            "n-brand-new",
            StickyConversationRouter.eligibleFreshNotifyForMatcher(
                latestAsk = null,
                latestNotify = freshNewOtherNotify,
                sticky = router.activeTarget(40_000L),
                atElapsedMs = 40_000L,
                atWallMs = WALL_BASE_MS + 40_000L,
            )?.id,
        )

        // Same notify 75s later (stale > 60s), while sticky (5m TTL) is still active: stays on sticky.
        val keptStickyOverStale = router.resolve(
            transcript = "Back to our refactor",
            match = null,
            latestAsk = null,
            latestNotify = freshNewOtherNotify,
            atElapsedMs = 100_000L,
            atWallMs = WALL_BASE_MS + 100_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", keptStickyOverStale.peer)
        assertTrue(keptStickyOverStale.viaSticky)

        // Notify belonging to the active sticky peer itself replies cleanly even if >60s old.
        val samePeerOlderNotify = waiting(
            id = "n-same-peer",
            mode = "notify",
            peer = "codex-1",
            label = "Codex",
            createdAtMs = WALL_BASE_MS + 12_000L,
            receivedAtElapsedMs = 12_000L,
        )
        val repliedSamePeer = router.resolve(
            transcript = "Great, now push it",
            match = null,
            latestAsk = null,
            latestNotify = samePeerOlderNotify,
            atElapsedMs = 120_000L,
            atWallMs = WALL_BASE_MS + 120_000L,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("n-same-peer", repliedSamePeer.message.id)
        assertEquals("Codex", repliedSamePeer.label)
    }

    @Test
    fun resolveDefaultTargetSessionAndBaselineTargetMatchResolvePrecedence() {
        val mainSession = session(peer = "main-peer", nickname = "Atlas", title = "Main Workspace")
        val gameSession = session(peer = "game-peer", nickname = "Nova", title = "WebGPU Game")
        val rigSession = session(peer = "rig-peer", nickname = "Bolt", title = "Animation Tool")
        val sessions = listOf(gameSession, mainSession, rigSession)

        // Default target resolution by peer, exact label, and full tokens (rejecting ambiguity).
        assertEquals(
            "main-peer",
            StickyConversationRouter.resolveDefaultTargetSession("main-peer", sessions)?.peer,
        )
        assertEquals(
            "main-peer",
            StickyConversationRouter.resolveDefaultTargetSession("Main Workspace", sessions)?.peer,
        )
        assertEquals(
            "game-peer",
            StickyConversationRouter.resolveDefaultTargetSession("webgpu game", sessions)?.peer,
        )
        assertNull(
            StickyConversationRouter.resolveDefaultTargetSession("nonexistent workspace", sessions),
        )

        val atElapsedMs = 100_000L
        val atWallMs = WALL_BASE_MS + 3_000_000L
        val sticky = StickyTarget(peer = "game-peer", source = "voxloop", label = "Nova", addressedAtMs = 40_000L)
        val ask = waiting(id = "ask-1", mode = "ask", peer = "rig-peer", label = "Bolt", createdAtMs = atWallMs - 10_000L, receivedAtElapsedMs = 90_000L)
        val staleNotify = waiting(id = "n-stale", mode = "notify", peer = "rig-peer", label = "Bolt", createdAtMs = atWallMs - 48L * 60_000L, receivedAtElapsedMs = 98_000L)
        val freshNewNotify = waiting(id = "n-fresh", mode = "notify", peer = "rig-peer", label = "Bolt", createdAtMs = atWallMs - 15_000L, receivedAtElapsedMs = 85_000L)
        val freshPreStickyNotify = waiting(id = "n-pre", mode = "notify", peer = "rig-peer", label = "Bolt", createdAtMs = atWallMs - 15_000L, receivedAtElapsedMs = 35_000L)

        // 1. Active ask beats sticky, notify, and default target.
        val askTarget = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = ask,
            latestNotify = freshNewNotify,
            sticky = sticky,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertEquals("rig-peer", askTarget?.peer)

        // 2. Brand-new fresh notify after sticky beats sticky.
        val freshBeatsSticky = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = freshNewNotify,
            sticky = sticky,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertEquals("rig-peer", freshBeatsSticky?.peer)

        // 3. Active sticky beats pre-sticky notify and stale reconnected notify.
        val stickyBeatsPreSticky = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = freshPreStickyNotify,
            sticky = sticky,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertEquals("game-peer", stickyBeatsPreSticky?.peer)

        val stickyBeatsStale = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = staleNotify,
            sticky = sticky,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertEquals("game-peer", stickyBeatsStale?.peer)

        // 4. Without sticky: fresh notify wins; stale notify falls through to defaultTargetSession!
        val freshWithoutSticky = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = freshNewNotify,
            sticky = null,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertEquals("rig-peer", freshWithoutSticky?.peer)

        val staleFallsToDefault = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = staleNotify,
            sticky = null,
            defaultTargetSession = mainSession,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertNotNull(staleFallsToDefault)
        assertEquals("main-peer", staleFallsToDefault?.peer)
        assertEquals("Atlas", staleFallsToDefault?.label)

        // 5. No default target + multiple sessions => null (never arbitrary first session).
        val ambiguousNoDefault = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = staleNotify,
            sticky = null,
            defaultTargetSession = null,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = sessions,
        )
        assertNull(ambiguousNoDefault)

        // 6. Sole listening session wins when no default target is configured.
        val soleTarget = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = null,
            latestNotify = null,
            sticky = null,
            defaultTargetSession = null,
            atElapsedMs = atElapsedMs,
            atWallMs = atWallMs,
            sessions = listOf(gameSession),
        )
        assertEquals("game-peer", soleTarget?.peer)
    }

    @Test
    fun excludesMessagesCreatedAtOrAfterRecordingStartedFromAutoReply() {
        val recordingStartedElapsedMs = 50_000L
        val olderNotify = waiting(id = "n-old", mode = "notify", peer = "codex-1", createdAtMs = WALL_BASE_MS + 40_000L, receivedAtElapsedMs = 40_000L)
        val newNotifyDuringRecording = waiting(id = "n-new", mode = "notify", peer = "nova-2", createdAtMs = WALL_BASE_MS + 50_500L, receivedAtElapsedMs = 50_500L)
        val exactBoundaryAsk = waiting(id = "a-eq", mode = "ask", peer = "claude-3", createdAtMs = WALL_BASE_MS + 50_000L, receivedAtElapsedMs = 50_000L)
        val newAskDuringRecording = waiting(id = "a-new", mode = "ask", peer = "claude-3", createdAtMs = WALL_BASE_MS + 51_200L, receivedAtElapsedMs = 51_200L)

        val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = listOf(olderNotify, newNotifyDuringRecording, exactBoundaryAsk, newAskDuringRecording),
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )
        assertNull(latestAsk)
        assertEquals("n-old", latestNotify?.id)

        // When only a brand-new message arrived during recording, routing keeps sticky target
        // instead of replying to (and cancelling TTS for) the unheard message.
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)
        val (filteredAsk, filteredNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = listOf(newNotifyDuringRecording, newAskDuringRecording),
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )
        assertNull(filteredAsk)
        assertNull(filteredNotify)

        val decision = router.resolve(
            transcript = "Continue refactoring the parser",
            match = null,
            latestAsk = filteredAsk,
            latestNotify = filteredNotify,
            atElapsedMs = 20_000L,
            atWallMs = WALL_BASE_MS + 20_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", decision.peer)
        assertTrue(decision.viaSticky)
    }

    @Test
    fun monotonicArrivalClockIgnoresServerWallClockSkew() {
        // Server wall clock is far ahead (or unrelated epoch), while local monotonic arrival
        // clearly occurred before recording started at elapsed=15_000ms.
        val recordingStartedElapsedMs = 15_000L
        val skewedAsk = waiting(
            id = "ask-skewed",
            mode = "ask",
            peer = "codex-1",
            createdAtMs = 1_700_000_030_000L,
            receivedAtElapsedMs = 10_000L,
        )
        val arrivedMidRecording = waiting(
            id = "ask-during",
            mode = "ask",
            peer = "nova-2",
            createdAtMs = 1_700_000_000_000L,
            receivedAtElapsedMs = 15_200L,
        )
        val olderEligibleNotify = waiting(
            id = "notify-1",
            mode = "notify",
            peer = "codex-1",
            createdAtMs = 1_700_000_010_000L,
            receivedAtElapsedMs = 9_500L,
        )
        val newerEligibleNotify = waiting(
            id = "notify-2",
            mode = "notify",
            peer = "nova-2",
            createdAtMs = 1_700_000_020_000L,
            receivedAtElapsedMs = 9_500L,
        )

        val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = listOf(
                skewedAsk,
                arrivedMidRecording,
                olderEligibleNotify,
                newerEligibleNotify,
            ),
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )
        assertEquals("ask-skewed", latestAsk?.id)
        assertEquals("notify-2", latestNotify?.id)
    }

    @Test
    fun serviceStateStatusSummaryReflectsStickyTargetLabel() {
        val locked = VoxLoopServiceState(
            serviceRunning = true,
            connected = true,
            alwaysListening = true,
            vadPhase = VadPhase.LISTENING,
            stickyTargetLabel = "Codex",
        )
        assertEquals("Listening · Talking to Codex", locked.statusSummary())

        val unlocked = locked.copy(stickyTargetLabel = null)
        assertEquals("Listening continuously · Tap to open", unlocked.statusSummary())
    }

    @Test
    fun hardPinBeatsExplicitAddressOtherAskFreshNotifyStickyAndDefaultTarget() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(peer = "sticky-peer", source = "voxloop", label = "Sticky", nowMs = 10_000L)

        val hardPinned = StickyTarget(
            peer = "pinned-peer",
            source = "agent-bus",
            label = "Builder",
            addressedAtMs = 0L,
        )
        val otherAsk = waiting(
            id = "ask-other",
            mode = "ask",
            peer = "other-ask-peer",
            label = "Reviewer",
            createdAtMs = WALL_BASE_MS + 19_000L,
            receivedAtElapsedMs = 19_000L,
        )
        val otherFreshNotify = waiting(
            id = "notify-other",
            mode = "notify",
            peer = "other-notify-peer",
            label = "Deploy",
            createdAtMs = WALL_BASE_MS + 19_500L,
            receivedAtElapsedMs = 19_500L,
        )
        val explicitOtherMatch = match(
            peer = "other-explicit-peer",
            displayName = "Nova",
            source = "voxloop",
            cleanedBody = "check the logs",
            explicitAddress = true,
        )

        val decision = router.resolve(
            transcript = "Nova, check the logs",
            match = explicitOtherMatch,
            latestAsk = otherAsk,
            latestNotify = otherFreshNotify,
            atElapsedMs = 20_000L,
            atWallMs = WALL_BASE_MS + 20_000L,
            hardPinned = hardPinned,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("pinned-peer", decision.peer)
        assertEquals("agent-bus", decision.source)
        assertEquals("Builder", decision.label)
        // Must preserve full raw transcript without stripping an accidentally matched prefix.
        assertEquals("Nova, check the logs", decision.text)
        assertFalse(decision.viaSticky)
    }

    @Test
    fun hardPinRepliesCleanlyToPinnedPeersOwnAskAndNotify() {
        val router = StickyConversationRouter()
        val hardPinned = StickyTarget(
            peer = "pinned-peer",
            source = "agent-bus",
            label = "Builder",
            addressedAtMs = 0L,
        )

        val ownAsk = waiting(
            id = "ask-pinned",
            mode = "ask",
            peer = "pinned-peer",
            label = "Builder",
            createdAtMs = WALL_BASE_MS + 10_000L,
            receivedAtElapsedMs = 10_000L,
        )
        val ownNotify = waiting(
            id = "notify-pinned",
            mode = "notify",
            peer = "pinned-peer",
            label = "Builder",
            createdAtMs = WALL_BASE_MS + 12_000L,
            receivedAtElapsedMs = 12_000L,
        )

        // When pinned peer has an active ask, reply to it with the full raw transcript.
        val askReply = router.resolve(
            transcript = "Nova, yes proceed with the release",
            match = match(peer = "nova-peer", displayName = "Nova", cleanedBody = "yes proceed with the release", explicitAddress = true),
            latestAsk = ownAsk,
            latestNotify = ownNotify,
            atElapsedMs = 20_000L,
            atWallMs = WALL_BASE_MS + 20_000L,
            hardPinned = hardPinned,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("ask-pinned", askReply.message.id)
        assertEquals("Builder", askReply.label)
        assertEquals("agent-bus", askReply.source)
        assertEquals("Nova, yes proceed with the release", askReply.text)

        // When no ask for pinned peer, replies to pinned peer's own notify cleanly.
        val notifyReply = router.resolve(
            transcript = "Looks good, ship it",
            match = null,
            latestAsk = waiting(id = "ask-other", mode = "ask", peer = "other-peer", label = "Other"),
            latestNotify = ownNotify,
            atElapsedMs = 95_000L,
            atWallMs = WALL_BASE_MS + 95_000L,
            hardPinned = hardPinned,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("notify-pinned", notifyReply.message.id)
        assertEquals("Builder", notifyReply.label)
        assertEquals("Looks good, ship it", notifyReply.text)
    }

    @Test
    fun resolveBaselineTargetReturnsHardPinImmediately() {
        val mainSession = session(peer = "main-peer", nickname = "Atlas", source = "voxloop")
        val pinnedSession = session(peer = "pinned-peer", nickname = "Builder", source = "agent-bus")
        val sticky = StickyTarget(peer = "main-peer", source = "voxloop", label = "Atlas", addressedAtMs = 40_000L)
        val otherAsk = waiting(
            id = "ask-other",
            mode = "ask",
            peer = "other-peer",
            label = "Other",
            createdAtMs = WALL_BASE_MS + 95_000L,
            receivedAtElapsedMs = 95_000L,
        )
        val hardPinned = StickyTarget(
            peer = "pinned-peer",
            source = null,
            label = "Builder",
            addressedAtMs = 0L,
        )

        val baseline = StickyConversationRouter.resolveBaselineTarget(
            latestAsk = otherAsk,
            latestNotify = null,
            sticky = sticky,
            defaultTargetSession = mainSession,
            atElapsedMs = 100_000L,
            atWallMs = WALL_BASE_MS + 100_000L,
            sessions = listOf(mainSession, pinnedSession),
            hardPinned = hardPinned,
        )
        assertNotNull(baseline)
        assertEquals("pinned-peer", baseline!!.peer)
        assertEquals("Builder", baseline.label)
        assertEquals("agent-bus", baseline.source)
    }

    @Test
    fun backToBackFollowUpRemainsStickyWhenRefreshedAfterSpeechOnset() {
        val router = StickyConversationRouter()
        val recordingStartedElapsedMs = 20_000L
        val recordingStartedWallMs = WALL_BASE_MS + recordingStartedElapsedMs

        // Previous reply/dispatch finishes 30ms after follow-up speech onset and refreshes sticky.
        router.recordRoutedTarget(
            peer = "codex-1",
            source = "agent-bus",
            label = "Codex",
            nowMs = recordingStartedElapsedMs + 30L,
        )

        val sticky = router.activeTarget(recordingStartedElapsedMs)
        assertNotNull(sticky)
        assertEquals("codex-1", sticky!!.peer)
        assertEquals("agent-bus", sticky.source)
        assertEquals("Codex", sticky.label)
        assertEquals(recordingStartedElapsedMs + 30L, sticky.addressedAtMs)

        val decision = router.resolve(
            transcript = "Also run the linter before pushing",
            match = match(
                peer = "default-agent",
                displayName = "Default",
                cleanedBody = "Also run the linter before pushing",
                explicitAddress = false,
            ),
            latestAsk = null,
            latestNotify = null,
            atElapsedMs = recordingStartedElapsedMs,
            atWallMs = recordingStartedWallMs,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("codex-1", decision.peer)
        assertEquals("agent-bus", decision.source)
        assertEquals("Codex", decision.label)
        assertEquals("Also run the linter before pushing", decision.text)
        assertTrue(decision.viaSticky)
    }

    @Test
    fun clearIfExpiredDoesNotClearStickyRefreshedAfterTimestamp() {
        val router = StickyConversationRouter()
        router.recordRoutedTarget(
            peer = "codex-1",
            source = "agent-bus",
            label = "Codex",
            nowMs = 20_030L,
        )

        assertFalse(router.clearIfExpired(20_000L))
        assertEquals("codex-1", router.lastAddressedPeer)
        assertEquals("Codex", router.lastAddressedLabel)
        assertEquals(20_030L, router.lastAddressedAtMs)
        assertEquals("codex-1", router.activeTarget(20_000L)?.peer)
    }
}
