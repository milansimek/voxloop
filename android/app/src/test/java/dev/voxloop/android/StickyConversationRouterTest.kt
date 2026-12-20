package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StickyConversationRouterTest {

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
        createdAtMs: Long = 1_000L,
        receivedAtElapsedMs: Long = createdAtMs,
    ) = TrackedWaitingMessage(
        id = id,
        mode = mode,
        agentPeer = peer,
        displayLabel = label,
        createdAtMs = createdAtMs,
        receivedAtElapsedMs = receivedAtElapsedMs,
    )

    @Test
    fun keepsRoutingFollowUpToStickyTargetWithin60SecondsInsteadOfDefaultCatchAll() {
        val router = StickyConversationRouter(ttlMs = 60_000L)

        // Initial explicit turn locks onto Codex.
        val first = router.resolve(
            transcript = "Codex, run the unit tests",
            match = match(peer = "codex-1", displayName = "Codex", cleanedBody = "run the unit tests", explicitAddress = true),
            latestAsk = null,
            latestNotify = null,
            nowMs = 10_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", first.peer)
        assertFalse(first.viaSticky)
        router.recordRoutedTarget(first.peer, first.source, first.label, nowMs = 10_000L)

        // Follow-up 15s later without repeating the name: server returns default catch-all (explicitAddress=false).
        val followUp = router.resolve(
            transcript = "And also check the integration suite",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "And also check the integration suite", explicitAddress = false),
            latestAsk = null,
            latestNotify = null,
            nowMs = 25_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", followUp.peer)
        assertEquals("agent-bus", followUp.source)
        assertEquals("Codex", followUp.label)
        assertEquals("And also check the integration suite", followUp.text)
        assertTrue(followUp.viaSticky)

        // Refreshing sticky extends the 60s window from 25_000L to 85_000L.
        router.recordRoutedTarget(followUp.peer, followUp.source, followUp.label, nowMs = 25_000L)
        assertEquals("codex-1", router.activeTarget(nowMs = 84_999L)?.peer)
        assertNull(router.activeTarget(nowMs = 85_000L))
    }

    @Test
    fun explicitAddressImmediatelySwitchesStickyTargetEvenWithinWindow() {
        val router = StickyConversationRouter(ttlMs = 60_000L)
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val switched = router.resolve(
            transcript = "Nova, check staging logs",
            match = match(peer = "nova-2", displayName = "Nova", source = "voxloop", cleanedBody = "check staging logs", explicitAddress = true),
            latestAsk = null,
            latestNotify = null,
            nowMs = 20_000L,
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
        val router = StickyConversationRouter(ttlMs = 60_000L)
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val ask = waiting(id = "ask-1", mode = "ask", peer = "claude-3", label = "Claude")

        // Non-explicit answer replies to the waiting ask.
        val reply = router.resolve(
            transcript = "Yes, ship it",
            match = match(peer = "default-agent", displayName = "Default", explicitAddress = false),
            latestAsk = ask,
            latestNotify = null,
            nowMs = 18_000L,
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
            nowMs = 19_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", override.peer)
        assertEquals("pause the build first", override.text)
    }

    @Test
    fun expiredStickyLockFallsBackToMatchDispatchDefaultTarget() {
        val router = StickyConversationRouter(ttlMs = 60_000L)
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val afterExpiry = router.resolve(
            transcript = "What is on my schedule?",
            match = match(peer = "default-agent", displayName = "Default", cleanedBody = "What is on my schedule?", explicitAddress = false),
            latestAsk = null,
            latestNotify = null,
            nowMs = 70_000L,
        ) as TranscriptRouteDecision.SendDispatch

        assertEquals("default-agent", afterExpiry.peer)
        assertFalse(afterExpiry.viaSticky)
        assertTrue(router.clearIfExpired(nowMs = 70_000L))
        assertNull(router.lastAddressedPeer)
    }

    @Test
    fun unrelatedWaitingNotifyDoesNotHijackActiveStickyConversation() {
        val router = StickyConversationRouter(ttlMs = 60_000L)
        router.recordRoutedTarget(peer = "codex-1", source = "agent-bus", label = "Codex", nowMs = 10_000L)

        val otherNotify = waiting(id = "n-1", mode = "notify", peer = "deploy-bot", label = "Deploy Bot")
        val keptSticky = router.resolve(
            transcript = "Add a regression test for that too",
            match = null,
            latestAsk = null,
            latestNotify = otherNotify,
            nowMs = 20_000L,
        ) as TranscriptRouteDecision.SendDispatch
        assertEquals("codex-1", keptSticky.peer)
        assertTrue(keptSticky.viaSticky)

        val samePeerNotify = waiting(id = "n-2", mode = "notify", peer = "codex-1", label = "Codex")
        val repliedNotify = router.resolve(
            transcript = "Great, now push it",
            match = null,
            latestAsk = null,
            latestNotify = samePeerNotify,
            nowMs = 21_000L,
        ) as TranscriptRouteDecision.ReplyMessage
        assertEquals("n-2", repliedNotify.message.id)
        assertEquals("Codex", repliedNotify.label)
    }

    @Test
    fun excludesMessagesCreatedAtOrAfterRecordingStartedFromAutoReply() {
        val recordingStartedElapsedMs = 50_000L
        val olderNotify = waiting(id = "n-old", mode = "notify", peer = "codex-1", createdAtMs = 40_000L)
        val newNotifyDuringRecording = waiting(id = "n-new", mode = "notify", peer = "nova-2", createdAtMs = 50_500L)
        val exactBoundaryAsk = waiting(id = "a-eq", mode = "ask", peer = "claude-3", createdAtMs = 50_000L)
        val newAskDuringRecording = waiting(id = "a-new", mode = "ask", peer = "claude-3", createdAtMs = 51_200L)

        val (latestAsk, latestNotify) = StickyConversationRouter.selectEligibleWaitingMessages(
            waitingMessages = listOf(olderNotify, newNotifyDuringRecording, exactBoundaryAsk, newAskDuringRecording),
            recordingStartedElapsedMs = recordingStartedElapsedMs,
        )
        assertNull(latestAsk)
        assertEquals("n-old", latestNotify?.id)

        // When only a brand-new message arrived during recording, routing keeps sticky target
        // instead of replying to (and cancelling TTS for) the unheard message.
        val router = StickyConversationRouter(ttlMs = 60_000L)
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
            nowMs = 20_000L,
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
}
