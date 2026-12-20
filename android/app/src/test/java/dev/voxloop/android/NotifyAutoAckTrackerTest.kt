package dev.voxloop.android

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

class NotifyAutoAckTrackerTest {

    private fun waitingMsg(
        id: String,
        mode: String = "notify",
        createdAtMs: Long,
        peer: String = "agent-a",
    ) = TrackedWaitingMessage(
        id = id,
        mode = mode,
        agentPeer = peer,
        displayLabel = peer,
        createdAtMs = createdAtMs,
    )

    @Test
    fun doesNotDismissPlayingNotifyWhenNewerMessageArrives() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)

        // A is still playing (not heard yet, active in queue) when B arrives.
        val dismissed = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgA.id || it == msgB.id },
        )

        assertTrue("Still-playing notify must not be dismissed", dismissed.isEmpty())
        assertFalse(tracker.isHeard(msgA.id))
    }

    @Test
    fun dismissesSupersededNotifyOncePlaybackFinishesWhileNewerIsWaiting() {
        val tracker = NotifyAutoAckTracker()
        val waiting = LinkedHashMap<String, TrackedWaitingMessage>()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)
        waiting[msgA.id] = msgA
        waiting[msgB.id] = msgB
        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)

        // A finishes playing cleanly while B is already waiting.
        tracker.recordHeard(msgA.id, cancelled = false)
        val toDismissA = tracker.drainSupersededHeardNotifies(
            waitingMessages = waiting.values,
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgB.id },
        )

        assertEquals(listOf(msgA.id), toDismissA)
        assertTrue(tracker.isHeard(msgA.id))
        assertTrue(tracker.isInFlight(msgA.id))
        waiting.remove(msgA.id)
        tracker.forget(msgA.id)

        // B stays waiting, and once B finishes playing it is still the newest so it stays waiting.
        tracker.recordHeard(msgB.id, cancelled = false)
        val toDismissB = tracker.drainSupersededHeardNotifies(
            waitingMessages = waiting.values,
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )

        assertTrue("Newest waiting notify must stay waiting after playback", toDismissB.isEmpty())
        assertTrue(tracker.isHeard(msgB.id))
        assertTrue(waiting.containsKey(msgB.id))
    }

    @Test
    fun dismissesEarlierHeardNotifyWhenNewerMessageArrivesLater() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        tracker.observeMessage(msgA.id, msgA.createdAtMs)

        // A finishes playing while it is the only waiting message -> kept waiting.
        tracker.recordHeard(msgA.id, cancelled = false)
        val onFinishA = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue(onFinishA.isEmpty())
        assertTrue(tracker.isHeard(msgA.id))

        // 30 seconds later, B arrives -> A is auto-dismissed and B stays waiting.
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 31_000L)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)
        val superseded = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgB.id },
        )

        assertEquals(listOf(msgA.id), superseded)
    }

    @Test
    fun neverAutoDismissesBlockingAskMessages() {
        val tracker = NotifyAutoAckTracker()
        val askA = waitingMsg("ask-a", mode = "ask", createdAtMs = 1_000L)
        val notifyB = waitingMsg("notify-b", mode = "notify", createdAtMs = 2_000L)
        tracker.observeMessage(askA.id, askA.createdAtMs)
        tracker.observeMessage(notifyB.id, notifyB.createdAtMs)

        // Ask A finishes while notify B is waiting -> ask A must NEVER be auto-dismissed.
        tracker.recordHeard(askA.id, cancelled = false)
        val onFinishAsk = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(askA, notifyB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Blocking ask must never be dismissed on finish", onFinishAsk.isEmpty())
        assertTrue(tracker.isHeard(askA.id))

        // Newer notify C arrives -> ask A must STILL never be auto-dismissed.
        val notifyC = waitingMsg("notify-c", mode = "notify", createdAtMs = 3_000L)
        tracker.observeMessage(notifyC.id, notifyC.createdAtMs)
        val superseded = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(askA, notifyC),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Blocking ask must never be dismissed on new arrival", superseded.isEmpty())

        // Conversely, an older heard notify IS dismissed when a newer blocking ask arrives.
        tracker.recordHeard(notifyB.id, cancelled = false)
        val askD = waitingMsg("ask-d", mode = "ask", createdAtMs = 4_000L)
        tracker.observeMessage(askD.id, askD.createdAtMs)
        val supersededByAsk = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(askA, notifyB, askD),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == askD.id },
        )
        assertEquals(listOf(notifyB.id), supersededByAsk)
    }

    @Test
    fun cancelledClipsAreNotMarkedHeardAndNotAutoDismissed() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)
        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)

        tracker.recordHeard(msgA.id, cancelled = true)
        val onCancelled = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )

        assertTrue("Cancelled clip must not be auto-dismissed", onCancelled.isEmpty())
        assertFalse("Cancelled clip must not be marked heard", tracker.isHeard(msgA.id))

        val msgC = waitingMsg("msg-c", mode = "notify", createdAtMs = 3_000L)
        tracker.observeMessage(msgC.id, msgC.createdAtMs)
        val superseded = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB, msgC),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Cancelled clip must remain unread when later messages arrive", superseded.isEmpty())
    }

    @Test
    fun defersSweepDuringRecordingAndSweepsImmediatelyWhenRecordingEnds() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        // A arrives and finishes playing while idle.
        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.recordHeard(msgA.id, cancelled = false)
        assertTrue(
            tracker.drainSupersededHeardNotifies(
                waitingMessages = listOf(msgA),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ).isEmpty(),
        )

        // User starts recording; B arrives mid-recording -> A must NOT be dismissed yet.
        tracker.observeMessage(msgB.id, msgB.createdAtMs)
        val duringRecording = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = true,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Must not dismiss older heard notify during active recording", duringRecording.isEmpty())

        // Recording & transcription end (no third message arrives!) -> A is immediately swept, B preserved.
        val afterRecordingEnds = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertEquals(listOf(msgA.id), afterRecordingEnds)
    }

    @Test
    fun watermarkSurvivesWhenSupersedingMessageIsRepliedBeforeRecordingEnds() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        // A arrives and finishes playing.
        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.recordHeard(msgA.id, cancelled = false)

        // User starts recording; B arrives while recording is active.
        tracker.observeMessage(msgB.id, msgB.createdAtMs)
        assertTrue(
            tracker.drainSupersededHeardNotifies(
                waitingMessages = listOf(msgA, msgB),
                isActiveSpeaker = true,
                isRecordingActive = true,
                isMessageActiveOrQueued = { false },
            ).isEmpty(),
        )

        // User's utterance replies to B, removing B from waitingMessages and calling forget(B)
        // BEFORE endTranscription() transitions isRecordingActive back to false.
        tracker.forget(msgB.id)

        // Now only A remains in waitingMessages, yet monotonic watermark still remembers B (t=2000).
        // When recording/transcription ends, A is auto-acked immediately without needing a third message.
        val afterTranscriptionEnds = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertEquals(listOf(msgA.id), afterTranscriptionEnds)
    }

    @Test
    fun persistsAndRestoresHeardIdsAcrossRestartWithoutAutoAckingNewest() {
        var persistedIds: List<String> = emptyList()
        val firstSession = NotifyAutoAckTracker(
            initialHeardIds = persistedIds,
            onHeardIdsChanged = { persistedIds = it },
        )

        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        firstSession.observeMessage(msgA.id, msgA.createdAtMs)
        firstSession.recordHeard(msgA.id, cancelled = false)
        assertEquals(listOf(msgA.id), persistedIds)

        // Service restarts (without clearing persisted heardIds).
        val restartedSession = NotifyAutoAckTracker(
            initialHeardIds = persistedIds,
            onHeardIdsChanged = { persistedIds = it },
        )
        assertTrue("Heard ID must survive restart", restartedSession.isHeard(msgA.id))

        // Reconnect queue_snapshot arrives with only [msgA] -> must NOT auto-ack newest notify.
        restartedSession.onQueueSnapshot(
            waitingMessages = listOf(msgA),
            isActiveSpeaker = true,
            isMessageActiveOrQueued = { false },
        )
        assertTrue(
            "Single newest waiting notify must remain waiting after restart",
            restartedSession.drainSupersededHeardNotifies(
                waitingMessages = listOf(msgA),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ).isEmpty(),
        )

        // Later msgB arrives -> msgA was persisted as heard and now auto-acks immediately.
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)
        restartedSession.observeMessage(msgB.id, msgB.createdAtMs)
        val dismissed = restartedSession.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgB.id },
        )
        assertEquals(listOf(msgA.id), dismissed)

        restartedSession.forget(msgA.id)
        assertTrue("Forgotten ID should be removed from persisted store", persistedIds.isEmpty())
    }

    @Test
    fun queueSnapshotSweepsPreExistingZombiesWhenActiveSpeakerWhilePreservingNewestAndAsks() {
        var persistedIds: List<String> = emptyList()
        val tracker = NotifyAutoAckTracker(
            initialHeardIds = emptyList(), // Simulates upgrade from pre-fix version with empty store
            onHeardIdsChanged = { persistedIds = it },
        )

        val askOld = waitingMsg("ask-1", mode = "ask", createdAtMs = 1_000L)
        val notifyZombie1 = waitingMsg("notify-1", mode = "notify", createdAtMs = 2_000L)
        val notifyPlaying = waitingMsg("notify-2", mode = "notify", createdAtMs = 3_000L)
        val notifyZombie3 = waitingMsg("notify-3", mode = "notify", createdAtMs = 4_000L)
        val notifyNewest = waitingMsg("notify-4", mode = "notify", createdAtMs = 5_000L)
        val snapshot = listOf(askOld, notifyZombie1, notifyPlaying, notifyZombie3, notifyNewest)

        // If NOT active speaker, snapshot must NOT mark anything heard or auto-ack anything.
        tracker.onQueueSnapshot(
            waitingMessages = snapshot,
            isActiveSpeaker = false,
            isMessageActiveOrQueued = { it == notifyPlaying.id },
        )
        assertTrue(persistedIds.isEmpty())
        assertTrue(
            tracker.drainSupersededHeardNotifies(
                waitingMessages = snapshot,
                isActiveSpeaker = false,
                isRecordingActive = false,
                isMessageActiveOrQueued = { it == notifyPlaying.id },
            ).isEmpty(),
        )

        // When active speaker, strictly superseded snapshot-only notifies are marked heard and swept,
        // while blocking ask, actively playing notify, and newest notify are all preserved.
        tracker.onQueueSnapshot(
            waitingMessages = snapshot,
            isActiveSpeaker = true,
            isMessageActiveOrQueued = { it == notifyPlaying.id },
        )
        assertFalse(tracker.isHeard(askOld.id))
        assertFalse(tracker.isHeard(notifyPlaying.id))
        assertFalse(tracker.isHeard(notifyNewest.id))
        assertTrue(tracker.isHeard(notifyZombie1.id))
        assertTrue(tracker.isHeard(notifyZombie3.id))

        val dismissed = tracker.drainSupersededHeardNotifies(
            waitingMessages = snapshot,
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == notifyPlaying.id },
        )
        assertEquals(listOf(notifyZombie1.id, notifyZombie3.id), dismissed)

        // Also verifies an older notify superseded by a newer blocking ask is swept while ask stays.
        val tracker2 = NotifyAutoAckTracker()
        val olderNotify = waitingMsg("n-old", mode = "notify", createdAtMs = 1_000L)
        val newestAsk = waitingMsg("a-new", mode = "ask", createdAtMs = 2_000L)
        tracker2.onQueueSnapshot(
            waitingMessages = listOf(olderNotify, newestAsk),
            isActiveSpeaker = true,
            isMessageActiveOrQueued = { false },
        )
        assertEquals(
            listOf(olderNotify.id),
            tracker2.drainSupersededHeardNotifies(
                waitingMessages = listOf(olderNotify, newestAsk),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ),
        )
    }

    @Test
    fun deduplicatesInFlightDismissalsAndRetriesAfterFailure() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.recordHeard(msgA.id, cancelled = false)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)

        // First sweep returns msgA and marks it in-flight.
        val firstSweep = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertEquals(listOf(msgA.id), firstSweep)
        assertTrue(tracker.isInFlight(msgA.id))

        // Second sweep while HTTP dismiss is in-flight must NOT return msgA again.
        val duplicateSweep = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("In-flight notify must not be double-dismissed", duplicateSweep.isEmpty())

        // On transient network failure, onDismissFailed clears in-flight while keeping heard status.
        tracker.onDismissFailed(msgA.id)
        assertFalse(tracker.isInFlight(msgA.id))
        assertTrue(tracker.isHeard(msgA.id))

        // Next sweep retries msgA.
        val retrySweep = tracker.drainSupersededHeardNotifies(
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertEquals(listOf(msgA.id), retrySweep)
        assertTrue(tracker.isInFlight(msgA.id))

        // On success, forget clears both in-flight and heard.
        tracker.forget(msgA.id)
        assertFalse(tracker.isInFlight(msgA.id))
        assertFalse(tracker.isHeard(msgA.id))
    }

    @Test
    fun respectsActiveQueueAndActiveSpeakerGuardsAndBoundsHeardSet() {
        val tracker = NotifyAutoAckTracker(maxHeardIds = 3)
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        tracker.observeMessage(msgA.id, msgA.createdAtMs)
        tracker.recordHeard(msgA.id, cancelled = false)
        tracker.observeMessage(msgB.id, msgB.createdAtMs)

        // Still active or queued in TTS -> must NEVER dismiss even if marked heard.
        assertTrue(
            tracker.drainSupersededHeardNotifies(
                waitingMessages = listOf(msgA, msgB),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { it == msgA.id },
            ).isEmpty(),
        )

        // Not active speaker -> must NEVER auto-dismiss.
        assertTrue(
            tracker.drainSupersededHeardNotifies(
                waitingMessages = listOf(msgA, msgB),
                isActiveSpeaker = false,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ).isEmpty(),
        )

        // Bounded eviction (maxHeardIds = 3).
        for (id in listOf("m2", "m3", "m4")) {
            tracker.recordHeard(id, cancelled = false)
        }
        assertEquals(3, tracker.heardCount())
        assertFalse("Oldest heard id should be evicted", tracker.isHeard(msgA.id))
        assertTrue(tracker.isHeard("m2"))
        assertTrue(tracker.isHeard("m3"))
        assertTrue(tracker.isHeard("m4"))

        // Clear resets heard IDs, in-flight IDs, and watermark.
        tracker.clear()
        assertEquals(0, tracker.heardCount())
        assertTrue(tracker.heardIdsSnapshot().isEmpty())
    }

    @Test
    fun integratesWithTtsPlaybackQueueToDismissAfterFinishWithoutInterruptingNextClip() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val tracker = NotifyAutoAckTracker()
            val waiting = ConcurrentHashMap<String, TrackedWaitingMessage>()
            val dismissed = Collections.synchronizedList(mutableListOf<String>())
            val playedUrls = Collections.synchronizedList(mutableListOf<String>())

            val aStarted = CompletableDeferred<Unit>()
            val allowAFinish = CompletableDeferred<Unit>()
            val aFinished = CompletableDeferred<Unit>()
            val bFinished = CompletableDeferred<Unit>()

            lateinit var queue: TtsPlaybackQueue
            queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                onItemFinished = { messageId, cancelled ->
                    assertFalse(
                        "Finished item should already be inactive in queue",
                        queue.isMessageActiveOrQueued(messageId),
                    )
                    tracker.recordHeard(messageId, cancelled = cancelled)
                    val toDismiss = tracker.drainSupersededHeardNotifies(
                        waitingMessages = waiting.values,
                        isActiveSpeaker = true,
                        isRecordingActive = false,
                        isMessageActiveOrQueued = { queue.isMessageActiveOrQueued(it) },
                    )
                    for (id in toDismiss) {
                        if (waiting.remove(id) != null) {
                            dismissed.add(id)
                            tracker.forget(id)
                        }
                    }
                    if (messageId == "msg-a") aFinished.complete(Unit)
                    if (messageId == "msg-b") bFinished.complete(Unit)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    playedUrls.add(url)
                    if (url == "/audio/a.ogg") {
                        aStarted.complete(Unit)
                        allowAFinish.await()
                    }
                },
            )

            // Message A arrives and begins playing.
            val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
            waiting[msgA.id] = msgA
            tracker.observeMessage(msgA.id, msgA.createdAtMs)
            queue.enqueueMessage(msgA.id, introAudioUrl = null, bodyAudioUrl = "/audio/a.ogg")
            withTimeout(2_000L) { aStarted.await() }
            assertTrue(queue.isMessageActiveOrQueued(msgA.id))

            // Message B arrives while A is mid-sentence -> A must NOT be dismissed yet!
            val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)
            waiting[msgB.id] = msgB
            tracker.observeMessage(msgB.id, msgB.createdAtMs)
            queue.enqueueMessage(msgB.id, introAudioUrl = null, bodyAudioUrl = "/audio/b.ogg")
            val onBArrival = tracker.drainSupersededHeardNotifies(
                waitingMessages = waiting.values,
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { queue.isMessageActiveOrQueued(it) },
            )
            assertTrue("A must not be dismissed while still playing", onBArrival.isEmpty())
            assertTrue(dismissed.isEmpty())
            assertTrue(waiting.containsKey(msgA.id))

            // Let A finish -> A is auto-dismissed, B plays cleanly to completion and stays waiting!
            allowAFinish.complete(Unit)
            withTimeout(2_000L) { aFinished.await() }
            withTimeout(2_000L) { bFinished.await() }

            assertEquals(listOf("/audio/a.ogg", "/audio/b.ogg"), playedUrls)
            assertEquals(listOf(msgA.id), dismissed)
            assertFalse(waiting.containsKey(msgA.id))
            assertTrue("Newest notify B must remain waiting", waiting.containsKey(msgB.id))
            queue.release()
        } finally {
            scope.cancel()
        }
    }
}
