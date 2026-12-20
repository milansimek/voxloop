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
import org.junit.Assert.assertNull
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

        // A is still playing (not heard yet, active in queue) when B arrives.
        val dismissed = tracker.findSupersededHeardNotifies(
            newestId = msgB.id,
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

        // A finishes playing cleanly while B is already waiting.
        val toDismissA = tracker.onPlaybackFinished(
            messageId = msgA.id,
            cancelled = false,
            waitingMessages = waiting.values,
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgB.id },
        )

        assertEquals(msgA.id, toDismissA)
        assertTrue(tracker.isHeard(msgA.id))
        waiting.remove(toDismissA)
        tracker.forget(msgA.id)

        // B stays waiting, and once B finishes playing it is still the newest so it stays waiting.
        val toDismissB = tracker.onPlaybackFinished(
            messageId = msgB.id,
            cancelled = false,
            waitingMessages = waiting.values,
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )

        assertNull("Newest waiting notify must stay waiting after playback", toDismissB)
        assertTrue(tracker.isHeard(msgB.id))
        assertTrue(waiting.containsKey(msgB.id))
    }

    @Test
    fun dismissesEarlierHeardNotifyWhenNewerMessageArrivesLater() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)

        // A finishes playing while it is the only waiting message -> kept waiting.
        val onFinishA = tracker.onPlaybackFinished(
            messageId = msgA.id,
            cancelled = false,
            waitingMessages = listOf(msgA),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertNull(onFinishA)
        assertTrue(tracker.isHeard(msgA.id))

        // 30 seconds later, B arrives -> A is auto-dismissed and B stays waiting.
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 31_000L)
        val superseded = tracker.findSupersededHeardNotifies(
            newestId = msgB.id,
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

        // Ask A finishes while notify B is waiting -> ask A must NEVER be auto-dismissed.
        val onFinishAsk = tracker.onPlaybackFinished(
            messageId = askA.id,
            cancelled = false,
            waitingMessages = listOf(askA, notifyB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertNull("Blocking ask must never be dismissed on finish", onFinishAsk)
        assertTrue(tracker.isHeard(askA.id))

        // Newer notify C arrives -> ask A must STILL never be auto-dismissed.
        val notifyC = waitingMsg("notify-c", mode = "notify", createdAtMs = 3_000L)
        val superseded = tracker.findSupersededHeardNotifies(
            newestId = notifyC.id,
            waitingMessages = listOf(askA, notifyC),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Blocking ask must never be dismissed on new arrival", superseded.isEmpty())

        // Conversely, an older heard notify IS dismissed when a newer blocking ask arrives.
        tracker.onPlaybackFinished(
            messageId = notifyB.id,
            cancelled = false,
            waitingMessages = listOf(notifyB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        val askD = waitingMsg("ask-d", mode = "ask", createdAtMs = 4_000L)
        val supersededByAsk = tracker.findSupersededHeardNotifies(
            newestId = askD.id,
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

        val onCancelled = tracker.onPlaybackFinished(
            messageId = msgA.id,
            cancelled = true,
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )

        assertNull("Cancelled clip must not be auto-dismissed", onCancelled)
        assertFalse("Cancelled clip must not be marked heard", tracker.isHeard(msgA.id))

        val msgC = waitingMsg("msg-c", mode = "notify", createdAtMs = 3_000L)
        val superseded = tracker.findSupersededHeardNotifies(
            newestId = msgC.id,
            waitingMessages = listOf(msgA, msgB, msgC),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Cancelled clip must remain unread when later messages arrive", superseded.isEmpty())
    }

    @Test
    fun doesNotDismissHeardNotifyWhileUserIsActivelyRecording() {
        val tracker = NotifyAutoAckTracker()
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        // A finishes earlier and is heard.
        assertNull(
            tracker.onPlaybackFinished(
                messageId = msgA.id,
                cancelled = false,
                waitingMessages = listOf(msgA),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ),
        )

        // User starts recording a reply; B arrives mid-recording -> A must NOT be dismissed.
        val duringRecording = tracker.findSupersededHeardNotifies(
            newestId = msgB.id,
            waitingMessages = listOf(msgA, msgB),
            isActiveSpeaker = true,
            isRecordingActive = true,
            isMessageActiveOrQueued = { false },
        )
        assertTrue("Must not dismiss older heard notify during active recording", duringRecording.isEmpty())

        // Also if B finishes playing while user is still recording and C is waiting -> do not dismiss mid-recording.
        val msgC = waitingMsg("msg-c", mode = "notify", createdAtMs = 3_000L)
        val onFinishWhileRecording = tracker.onPlaybackFinished(
            messageId = msgB.id,
            cancelled = false,
            waitingMessages = listOf(msgA, msgB, msgC),
            isActiveSpeaker = true,
            isRecordingActive = true,
            isMessageActiveOrQueued = { false },
        )
        assertNull("Must not dismiss on playback finish while recording is active", onFinishWhileRecording)
        assertTrue("Completed playback should still be remembered as heard", tracker.isHeard(msgB.id))

        // Once recording ends and another message arrives, previously heard notifies can be dismissed.
        val msgD = waitingMsg("msg-d", mode = "notify", createdAtMs = 4_000L)
        val afterRecording = tracker.findSupersededHeardNotifies(
            newestId = msgD.id,
            waitingMessages = listOf(msgA, msgB, msgD),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { it == msgD.id },
        )
        assertEquals(listOf(msgA.id, msgB.id), afterRecording)
    }

    @Test
    fun respectsActiveQueueAndActiveSpeakerGuardsAndBoundsHeardSet() {
        val tracker = NotifyAutoAckTracker(maxHeardIds = 3)
        val msgA = waitingMsg("msg-a", mode = "notify", createdAtMs = 1_000L)
        val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)

        // Mark msg-a heard.
        tracker.onPlaybackFinished(
            messageId = msgA.id,
            cancelled = false,
            waitingMessages = listOf(msgA),
            isActiveSpeaker = true,
            isRecordingActive = false,
            isMessageActiveOrQueued = { false },
        )

        // Still active or queued in TTS -> must NEVER dismiss even if marked heard.
        assertTrue(
            tracker.findSupersededHeardNotifies(
                newestId = msgB.id,
                waitingMessages = listOf(msgA, msgB),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { it == msgA.id },
            ).isEmpty(),
        )

        // Not active speaker -> must NEVER auto-dismiss.
        assertTrue(
            tracker.findSupersededHeardNotifies(
                newestId = msgB.id,
                waitingMessages = listOf(msgA, msgB),
                isActiveSpeaker = false,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            ).isEmpty(),
        )

        // Bounded eviction (maxHeardIds = 3).
        for (id in listOf("m2", "m3", "m4")) {
            tracker.onPlaybackFinished(
                messageId = id,
                cancelled = false,
                waitingMessages = emptyList(),
                isActiveSpeaker = true,
                isRecordingActive = false,
                isMessageActiveOrQueued = { false },
            )
        }
        assertEquals(3, tracker.heardCount())
        assertFalse("Oldest heard id should be evicted", tracker.isHeard(msgA.id))
        assertTrue(tracker.isHeard("m2"))
        assertTrue(tracker.isHeard("m3"))
        assertTrue(tracker.isHeard("m4"))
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
                    val toDismiss = tracker.onPlaybackFinished(
                        messageId = messageId,
                        cancelled = cancelled,
                        waitingMessages = waiting.values,
                        isActiveSpeaker = true,
                        isRecordingActive = false,
                        isMessageActiveOrQueued = { queue.isMessageActiveOrQueued(it) },
                    )
                    if (toDismiss != null && waiting.remove(toDismiss) != null) {
                        dismissed.add(toDismiss)
                        tracker.forget(toDismiss)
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
            queue.enqueueMessage(msgA.id, introAudioUrl = null, bodyAudioUrl = "/audio/a.ogg")
            withTimeout(2_000L) { aStarted.await() }
            assertTrue(queue.isMessageActiveOrQueued(msgA.id))

            // Message B arrives while A is mid-sentence -> A must NOT be dismissed yet!
            val msgB = waitingMsg("msg-b", mode = "notify", createdAtMs = 2_000L)
            waiting[msgB.id] = msgB
            queue.enqueueMessage(msgB.id, introAudioUrl = null, bodyAudioUrl = "/audio/b.ogg")
            val onBArrival = tracker.findSupersededHeardNotifies(
                newestId = msgB.id,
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
