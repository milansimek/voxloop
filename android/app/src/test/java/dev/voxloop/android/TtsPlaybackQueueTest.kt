package dev.voxloop.android

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Collections
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.PI
import kotlin.math.sin

class TtsPlaybackQueueTest {

    @Test
    fun playsImmediatelyInFifoOrderWhenUserIsIdle() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val sleepCalls = AtomicInteger(0)
            val allPlayed = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                sleeper = {
                    sleepCalls.incrementAndGet()
                    delay(it)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (played.size == 2) allPlayed.complete(Unit)
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")

            withTimeout(2_000L) { allPlayed.await() }
            assertEquals(listOf("/audio/m1.ogg", "/audio/m2.ogg"), played)
            assertEquals("Idle playback should not incur breath delay", 0, sleepCalls.get())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun defersAllEnqueuedClipsWhileUserIsSpeakingAndReleasesInFifoOrderAfterBreathDelay() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val allPlayed = CompletableDeferred<Unit>()
            val breathStarted = CompletableDeferred<Long>()
            val allowBreathToFinish = CompletableDeferred<Unit>()
            val clock = AtomicLong(1_000L)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    if (!breathStarted.isCompleted) {
                        breathStarted.complete(ms)
                    }
                    allowBreathToFinish.await()
                    clock.addAndGet(ms)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (played.size == 4) allPlayed.complete(Unit)
                },
            )

            queue.setUserSpeaking(true)
            assertTrue(queue.isUserSpeaking())
            assertTrue(queue.isPlaybackHeld())

            queue.enqueueMessage("m1", introAudioUrl = "/audio/m1_intro.ogg", bodyAudioUrl = null)
            queue.onMessageAudioReady("m1", audioUrl = "/audio/m1_body.ogg", error = null)
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            queue.enqueueMessage("m3", introAudioUrl = null, bodyAudioUrl = "/audio/m3.ogg")

            // Give the consumer coroutine plenty of time to prove nothing starts while speaking.
            delay(80L)
            assertTrue("Expected no clips to play while user is speaking", played.isEmpty())

            // User finishes speaking -> breath delay begins; clips MUST still stay held until breath elapses.
            queue.setUserSpeaking(false)
            val requestedBreathMs = withTimeout(2_000L) { breathStarted.await() }
            assertEquals(250L, requestedBreathMs)
            assertTrue("Playback should remain held during breath delay", queue.isPlaybackHeld())
            assertTrue("No clip may start before breath delay finishes", played.isEmpty())

            // Complete breath delay -> deferred clips drain automatically in exact FIFO order.
            allowBreathToFinish.complete(Unit)
            withTimeout(2_000L) { allPlayed.await() }

            assertEquals(
                listOf(
                    "/audio/m1_intro.ogg",
                    "/audio/m1_body.ogg",
                    "/audio/m2.ogg",
                    "/audio/m3.ogg",
                ),
                played,
            )
            assertFalse(queue.isPlaybackHeld())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun resumingSpeechDuringBreathDelayKeepsClipsHeldUntilFreshBreathDelay() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val clipPlayed = CompletableDeferred<Unit>()
            val firstBreathStarted = CompletableDeferred<Long>()
            val releaseFirstSleep = CompletableDeferred<Unit>()
            val secondBreathStarted = CompletableDeferred<Long>()
            val releaseSecondSleep = CompletableDeferred<Unit>()
            val sleepCount = AtomicInteger(0)
            val clock = AtomicLong(5_000L)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    when (sleepCount.incrementAndGet()) {
                        1 -> {
                            firstBreathStarted.complete(ms)
                            releaseFirstSleep.await()
                            clock.addAndGet(ms)
                        }
                        else -> {
                            if (!secondBreathStarted.isCompleted) {
                                secondBreathStarted.complete(ms)
                            }
                            releaseSecondSleep.await()
                            clock.addAndGet(ms)
                        }
                    }
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    clipPlayed.complete(Unit)
                },
            )

            queue.setUserSpeaking(true)
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")

            // VAD stops speaking -> starts first 250ms breath delay
            queue.setUserSpeaking(false)
            assertEquals(250L, withTimeout(2_000L) { firstBreathStarted.await() })

            // Before breath delay finishes, transcription (or continued speech) re-engages gate!
            clock.addAndGet(100L)
            queue.setUserSpeaking(true)
            releaseFirstSleep.complete(Unit)

            // Even after the original sleep completes, clip MUST remain deferred because user is speaking again.
            delay(80L)
            assertTrue("Clip must remain deferred when user resumes speaking during breath delay", played.isEmpty())

            // Now user finishes speaking / transcribing -> fresh 250ms breath delay starts
            queue.setUserSpeaking(false)
            assertEquals(250L, withTimeout(2_000L) { secondBreathStarted.await() })
            assertTrue(played.isEmpty())

            releaseSecondSleep.complete(Unit)
            withTimeout(2_000L) { clipPlayed.await() }
            assertEquals(listOf("/audio/m1.ogg"), played)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun redundantFalseCallsDoNotExtendBreathDelay() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val clipPlayed = CompletableDeferred<Unit>()
            val breathStarted = CompletableDeferred<Unit>()
            val finishBreath = CompletableDeferred<Unit>()
            val sleepCalls = AtomicInteger(0)
            val clock = AtomicLong(10_000L)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    sleepCalls.incrementAndGet()
                    if (!breathStarted.isCompleted) breathStarted.complete(Unit)
                    finishBreath.await()
                    clock.addAndGet(ms)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    clipPlayed.complete(Unit)
                },
            )

            queue.setUserSpeaking(true)
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.setUserSpeaking(false)
            withTimeout(2_000L) { breathStarted.await() }

            // Simulate repeated 65ms VAD LISTENING ticks calling setUserSpeaking(false)
            repeat(5) {
                clock.addAndGet(40L)
                queue.setUserSpeaking(false)
            }

            finishBreath.complete(Unit)
            withTimeout(2_000L) { clipPlayed.await() }
            assertEquals(listOf("/audio/m1.ogg"), played)
            assertEquals("Redundant false ticks must not schedule extra breath sleeps", 1, sleepCalls.get())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun cancelledMessageWhileDeferredIsSkippedAndFollowingMessagesStillPlayInOrder() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val allPlayed = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 30L,
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (played.size == 2) allPlayed.complete(Unit)
                },
            )

            queue.setUserSpeaking(true)
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            queue.enqueueMessage("m3", introAudioUrl = null, bodyAudioUrl = "/audio/m3.ogg")

            // User's utterance answered m1 before m1 ever played
            delay(40L)
            queue.cancelMessage("m1")

            queue.setUserSpeaking(false)
            withTimeout(2_000L) { allPlayed.await() }
            assertEquals(listOf("/audio/m2.ogg", "/audio/m3.ogg"), played)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun holdsAsyncBodyClipIfUserStartsSpeakingAfterIntro() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val introPlayed = CompletableDeferred<Unit>()
            val bodyPlayed = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 30L,
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (url.endsWith("intro.ogg")) introPlayed.complete(Unit)
                    if (url.endsWith("body.ogg")) bodyPlayed.complete(Unit)
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = "/audio/intro.ogg", bodyAudioUrl = null)
            withTimeout(2_000L) { introPlayed.await() }

            // User starts speaking before body synthesis finishes
            queue.setUserSpeaking(true)
            queue.onMessageAudioReady("m1", audioUrl = "/audio/body.ogg", error = null)

            delay(80L)
            assertEquals(listOf("/audio/intro.ogg"), played)

            // User finishes speaking -> body releases automatically
            queue.setUserSpeaking(false)
            withTimeout(2_000L) { bodyPlayed.await() }
            assertEquals(listOf("/audio/intro.ogg", "/audio/body.ogg"), played)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun zeroDeadlockBetweenUserSpeakingGateAndVadEchoGate() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val vad = VadStateMachine(silenceTimeoutMs = 400L, sensitivity = VadSensitivity.MEDIUM)
            val now = AtomicLong(1_000L)
            val played = Collections.synchronizedList(mutableListOf<String>())
            val m1Started = CompletableDeferred<Unit>()
            val finishM1 = CompletableDeferred<Unit>()
            val deferredDone = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 30L,
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    vad.setTtsPlaying(true, now.get())
                    try {
                        played.add(url)
                        if (url == "/audio/m1.ogg") {
                            m1Started.complete(Unit)
                            finishM1.await()
                        }
                    } finally {
                        vad.setTtsPlaying(false, now.get())
                    }
                    if (played.size == 3) deferredDone.complete(Unit)
                },
            )

            // 1. User is idle listening -> m1 plays immediately and echo-gates VAD
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            withTimeout(2_000L) { m1Started.await() }
            val duringTts = vad.processFrame(speechFrame(0.35), now.get())
            assertEquals(VadPhase.ECHO_GATED, duringTts.phase)
            finishM1.complete(Unit)

            // Advance past 450ms echo cooldown so VAD resumes listening
            delay(30L)
            now.addAndGet(500L)

            // 2. User starts speaking -> VAD transitions to SPEAKING -> queue holds incoming clips
            var enteredSpeaking = false
            repeat(15) {
                val res = vad.processFrame(speechFrame(0.30), now.addAndGet(20L))
                queue.setUserSpeaking(res.phase == VadPhase.SPEAKING)
                if (res.phase == VadPhase.SPEAKING) enteredSpeaking = true
            }
            assertTrue("Expected VAD to enter SPEAKING after echo cooldown", enteredSpeaking)
            assertTrue(queue.isUserSpeaking())

            // Agent messages arrive while user is speaking -> MUST stay deferred and NOT echo-gate VAD!
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            queue.enqueueMessage("m3", introAudioUrl = null, bodyAudioUrl = "/audio/m3.ogg")
            delay(60L)
            assertEquals(listOf("/audio/m1.ogg"), played)

            // User finishes speaking -> VAD captures complete utterance without being interrupted by TTS
            var utterance: ShortArray? = null
            repeat(25) {
                val res = vad.processFrame(silenceFrame(), now.addAndGet(20L))
                if (res.completedUtterancePcm != null) {
                    utterance = res.completedUtterancePcm
                }
            }
            assertNotNull("Expected user utterance to complete without echo-gate interruption", utterance)

            // 3. Transcribing keeps gate held; once transcribing ends, deferred m2 and m3 drain FIFO!
            queue.setUserSpeaking(true) // transcribing = true
            delay(60L)
            assertEquals(listOf("/audio/m1.ogg"), played)

            queue.setUserSpeaking(false) // speaking == false && transcribing == false
            withTimeout(2_000L) { deferredDone.await() }
            assertEquals(listOf("/audio/m1.ogg", "/audio/m2.ogg", "/audio/m3.ogg"), played)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun cancellingActivePlayingClipUnblocksQueueAndPlaysNextMessageWithoutDeadlock() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val started = Collections.synchronizedList(mutableListOf<String>())
            val completed = Collections.synchronizedList(mutableListOf<String>())
            val m1Started = CompletableDeferred<Unit>()
            val m2Completed = CompletableDeferred<Unit>()
            val stopCalls = AtomicInteger(0)
            val activeStopper = java.util.concurrent.atomic.AtomicReference<(() -> Unit)?>(null)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                onStopActiveClip = {
                    stopCalls.incrementAndGet()
                    activeStopper.getAndSet(null)?.invoke()
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    started.add(url)
                    if (url == "/audio/m1.ogg") {
                        // Simulate TtsAudioPlayer.playFileBlocking suspending until either
                        // MediaPlayer finishes or stopActiveMediaPlayer() invokes the stopper.
                        kotlinx.coroutines.suspendCancellableCoroutine<Unit> { cont ->
                            val finished = java.util.concurrent.atomic.AtomicBoolean(false)
                            lateinit var stopper: () -> Unit
                            stopper = {
                                if (finished.compareAndSet(false, true)) {
                                    activeStopper.compareAndSet(stopper, null)
                                    if (cont.isActive) {
                                        cont.resumeWith(Result.success(Unit))
                                    }
                                }
                            }
                            activeStopper.set(stopper)
                            cont.invokeOnCancellation { stopper() }
                            m1Started.complete(Unit)
                        }
                    } else {
                        completed.add(url)
                        if (url == "/audio/m2.ogg") {
                            m2Completed.complete(Unit)
                        }
                    }
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")

            withTimeout(2_000L) { m1Started.await() }
            queue.cancelMessage("m1")

            withTimeout(2_000L) { m2Completed.await() }
            assertEquals("Expected onStopActiveClip to be invoked once for active clip", 1, stopCalls.get())
            assertEquals(listOf("/audio/m1.ogg", "/audio/m2.ogg"), started)
            assertEquals(listOf("/audio/m2.ogg"), completed)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun enqueueMessageAndAudioReadyHandleBlankAndNullUrlsCleanly() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val m3Played = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                bodyReadyTimeoutMs = 150L,
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (url == "/audio/m3.ogg") {
                        m3Played.complete(Unit)
                    }
                },
            )

            // Message with blank intro and null body, followed by null/error audio_ready -> must not wedge queue
            queue.enqueueMessage("m1", introAudioUrl = "   ", bodyAudioUrl = null)
            queue.onMessageAudioReady("m1", audioUrl = "   ", error = null)

            // Message whose audio_ready reports an error -> skipped cleanly
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = null)
            queue.onMessageAudioReady("m2", audioUrl = "/audio/ignored.ogg", error = "synthesis failed")

            // Unqueued audio_ready with blank URL -> ignored, must not enqueue garbage
            queue.onMessageAudioReady("m_orphan", audioUrl = " ", error = null)

            // Subsequent valid message plays normally
            queue.enqueueMessage("m3", introAudioUrl = null, bodyAudioUrl = "/audio/m3.ogg")

            withTimeout(2_000L) { m3Played.await() }
            assertEquals(listOf("/audio/m3.ogg"), played)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun holdsQueuedClipsWhileExternalMediaPlaysAndResumesFifoAfterSettleDelay() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val allPlayed = CompletableDeferred<Unit>()
            val settleStarted = CompletableDeferred<Long>()
            val finishSettle = CompletableDeferred<Unit>()
            val clock = AtomicLong(2_000L)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                mediaResumeDelayMs = 600L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    if (!settleStarted.isCompleted) settleStarted.complete(ms)
                    finishSettle.await()
                    clock.addAndGet(ms)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (played.size == 2) allPlayed.complete(Unit)
                },
            )

            queue.setExternalMediaPlaying(true)
            assertTrue(queue.isExternalMediaPlaying())
            assertFalse(queue.isUserSpeaking())
            assertTrue(queue.isPlaybackHeld())

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            queue.enqueueMessage("m3", introAudioUrl = null, bodyAudioUrl = "/audio/m3.ogg")

            delay(80L)
            assertTrue("No clip may start while external media is active", played.isEmpty())

            // Cancel m2 while held -> must be skipped when media stops!
            queue.cancelMessage("m2")

            // Media pauses -> 600ms settle delay begins
            queue.setExternalMediaPlaying(false)
            assertEquals(600L, withTimeout(2_000L) { settleStarted.await() })
            assertTrue("Clips must stay held during 600ms media settle delay", played.isEmpty())

            finishSettle.complete(Unit)
            withTimeout(2_000L) { allPlayed.await() }
            assertEquals(listOf("/audio/m1.ogg", "/audio/m3.ogg"), played)
            assertFalse(queue.isPlaybackHeld())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun externalMediaGateIsIndependentOfUserSpeakingAndSupportsImmediateRelease() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val clipPlayed = CompletableDeferred<Unit>()
            val sleepCalls = AtomicInteger(0)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                mediaResumeDelayMs = 600L,
                sleeper = {
                    sleepCalls.incrementAndGet()
                    delay(it)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    clipPlayed.complete(Unit)
                },
            )

            queue.setUserSpeaking(true)
            queue.setExternalMediaPlaying(true)
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")

            // User stops speaking, but external media is STILL playing -> must stay held!
            queue.setUserSpeaking(false)
            delay(80L)
            assertTrue("Clip must remain held while external media is still active", played.isEmpty())

            // User toggles off pauseDuringMediaPlayback -> immediate release skips 600ms settle!
            queue.setExternalMediaPlaying(false, immediate = true)
            withTimeout(2_000L) { clipPlayed.await() }
            assertEquals(listOf("/audio/m1.ogg"), played)
            assertEquals("Immediate release must not sleep for mediaResumeDelayMs", 0, sleepCalls.get())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun notifiesPrefetchHookWhenBodyUrlArrivesAndDropsOnCancel() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val prefetched = Collections.synchronizedList(mutableListOf<Pair<String, String>>())
            val dropped = Collections.synchronizedList(mutableListOf<String>())

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                onBodyUrlAvailable = { id, url -> prefetched.add(id to url) },
                onMessageDropped = { id -> dropped.add(id) },
                playClip = { _, _, awaitGateOpen -> awaitGateOpen() },
            )

            queue.setExternalMediaPlaying(true)
            queue.enqueueMessage("m1", introAudioUrl = "/audio/m1_intro.ogg", bodyAudioUrl = null)
            assertTrue(prefetched.isEmpty())

            queue.onMessageAudioReady("m1", audioUrl = "/audio/m1_body.ogg", error = null)
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2_body.ogg")

            assertEquals(
                listOf("m1" to "/audio/m1_body.ogg", "m2" to "/audio/m2_body.ogg"),
                prefetched,
            )

            queue.cancelMessage("m1")
            assertTrue("Cancelling m1 must notify drop hook for prefetch cleanup", dropped.contains("m1"))
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun firesOnItemFinishedWhenCanPlayItemReturnsFalse() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val finished = CompletableDeferred<Pair<String, Boolean>>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                canPlayItem = { false },
                onItemFinished = { id, cancelled ->
                    if (!finished.isCompleted) {
                        finished.complete(id to cancelled)
                    }
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")

            val result = withTimeout(2_000L) { finished.await() }
            assertEquals("m1" to false, result)
            assertTrue("Clip must not play when canPlayItem is false", played.isEmpty())
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun firesOnItemFinishedForCancelledQueuedItemAndTracksBusyState() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val played = Collections.synchronizedList(mutableListOf<String>())
            val finished = Collections.synchronizedList(mutableListOf<Pair<String, Boolean>>())
            val bothFinished = CompletableDeferred<Unit>()
            val m2Started = CompletableDeferred<Unit>()
            val allowM2Finish = CompletableDeferred<Unit>()

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                onItemFinished = { id, cancelled ->
                    finished.add(id to cancelled)
                    if (finished.size == 2) bothFinished.complete(Unit)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    played.add(url)
                    if (url == "/audio/m2.ogg") {
                        m2Started.complete(Unit)
                        allowM2Finish.await()
                    }
                },
            )

            assertFalse(queue.hasActiveOrQueuedItems())
            queue.setUserSpeaking(true)
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            assertTrue(queue.hasActiveOrQueuedItems())

            queue.cancelMessage("m1")
            queue.setUserSpeaking(false)

            withTimeout(2_000L) { m2Started.await() }
            assertTrue(queue.hasActiveOrQueuedItems())
            allowM2Finish.complete(Unit)

            withTimeout(2_000L) { bothFinished.await() }
            // Give consumer finally block a moment to remove m2 from itemsById.
            delay(30L)
            assertFalse(queue.hasActiveOrQueuedItems())
            assertEquals(listOf("/audio/m2.ogg"), played)
            assertEquals(listOf("m1" to true, "m2" to false), finished)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun slowPlaybackRateExtendsClipTimeoutWithoutShrinkingFastTimeout() {
        val base = TtsAudioPlayer.MAX_CLIP_PLAY_MS
        assertEquals(base, TtsAudioPlayer.effectiveMaxClipPlayMs(1.0f))
        assertEquals(base, TtsAudioPlayer.effectiveMaxClipPlayMs(1.5f))
        assertEquals(base, TtsAudioPlayer.effectiveMaxClipPlayMs(2.0f))
        assertEquals(base, TtsAudioPlayer.effectiveMaxClipPlayMs(Float.NaN))
        assertEquals((base / 0.75f).toLong(), TtsAudioPlayer.effectiveMaxClipPlayMs(0.75f))
        assertEquals((base / 0.5f).toLong(), TtsAudioPlayer.effectiveMaxClipPlayMs(0.5f))
        assertEquals((base / 0.5f).toLong(), TtsAudioPlayer.effectiveMaxClipPlayMs(0.1f))
    }

    @Test
    fun clearAllStopsActiveClipCancelsQueuedItemsAndClearsCurrentMessageId() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val started = Collections.synchronizedList(mutableListOf<String>())
            val finished = Collections.synchronizedList(mutableListOf<Pair<String, Boolean>>())
            val m1Started = CompletableDeferred<Unit>()
            val allFinished = CompletableDeferred<Unit>()
            val stopCalls = AtomicInteger(0)
            val activeStopper = java.util.concurrent.atomic.AtomicReference<(() -> Unit)?>(null)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 0L,
                onStopActiveClip = {
                    stopCalls.incrementAndGet()
                    activeStopper.getAndSet(null)?.invoke()
                },
                onItemFinished = { id, cancelled ->
                    finished.add(id to cancelled)
                    if (finished.size == 2) allFinished.complete(Unit)
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    started.add(url)
                    if (url == "/audio/m1.ogg") {
                        kotlinx.coroutines.suspendCancellableCoroutine<Unit> { cont ->
                            val done = java.util.concurrent.atomic.AtomicBoolean(false)
                            lateinit var stopper: () -> Unit
                            stopper = {
                                if (done.compareAndSet(false, true)) {
                                    activeStopper.compareAndSet(stopper, null)
                                    if (cont.isActive) cont.resumeWith(Result.success(Unit))
                                }
                            }
                            activeStopper.set(stopper)
                            cont.invokeOnCancellation { stopper() }
                            m1Started.complete(Unit)
                        }
                    }
                },
            )

            assertEquals(null, queue.currentMessageId())
            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")

            withTimeout(2_000L) { m1Started.await() }
            assertEquals("m1", queue.currentMessageId())
            assertTrue(queue.hasActiveOrQueuedItems())

            queue.clearAll()

            withTimeout(2_000L) { allFinished.await() }
            delay(30L)
            assertEquals(1, stopCalls.get())
            assertEquals(null, queue.currentMessageId())
            assertFalse(queue.hasActiveOrQueuedItems())
            assertEquals(listOf("/audio/m1.ogg"), started)
            assertEquals(listOf("m1" to true, "m2" to true), finished)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun userSpeakingPausesActiveClipAndResumesAfterBreathDelayWithoutFinishingPrematurely() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val m1Started = CompletableDeferred<Unit>()
            val finishM1 = CompletableDeferred<Unit>()
            val pauseCount = AtomicInteger(0)
            val resumeCount = AtomicInteger(0)
            val resumed = CompletableDeferred<Unit>()
            val breathStarted = CompletableDeferred<Long>()
            val allowBreathFinish = CompletableDeferred<Unit>()
            val finished = Collections.synchronizedList(mutableListOf<Pair<String, Boolean>>())
            val m1Finished = CompletableDeferred<Unit>()
            val clock = AtomicLong(2_000L)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 250L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    if (!breathStarted.isCompleted) {
                        breathStarted.complete(ms)
                    }
                    allowBreathFinish.await()
                    clock.addAndGet(ms)
                },
                onPauseActiveClip = {
                    pauseCount.incrementAndGet()
                    true
                },
                onResumeActiveClip = {
                    resumeCount.incrementAndGet()
                    if (!resumed.isCompleted) resumed.complete(Unit)
                },
                onItemFinished = { id, cancelled ->
                    finished.add(id to cancelled)
                    if (id == "m1" && !m1Finished.isCompleted) m1Finished.complete(Unit)
                },
                playClip = { _, _, awaitGateOpen ->
                    awaitGateOpen()
                    m1Started.complete(Unit)
                    finishM1.await()
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            withTimeout(2_000L) { m1Started.await() }

            // User barges in -> pauses active clip immediately without finishing the message.
            queue.setUserSpeaking(true)
            assertEquals(1, pauseCount.get())
            assertTrue(queue.isActiveClipPaused())
            assertTrue("Pausing must not call onItemFinished prematurely", finished.isEmpty())
            assertEquals("m1", queue.currentMessageId())

            // User stops speaking -> waits full 250ms breath delay before resuming.
            queue.setUserSpeaking(false)
            assertEquals(250L, withTimeout(2_000L) { breathStarted.await() })
            assertEquals("Must not resume before breath delay finishes", 0, resumeCount.get())

            allowBreathFinish.complete(Unit)
            withTimeout(2_000L) { resumed.await() }
            assertEquals(1, resumeCount.get())
            assertFalse(queue.isActiveClipPaused())
            assertTrue("Resuming must still not finish message until clip ends", finished.isEmpty())

            // Clip completes normally -> now onItemFinished(m1, false) fires.
            finishM1.complete(Unit)
            withTimeout(2_000L) { m1Finished.await() }
            assertEquals(listOf("m1" to false), finished)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun cancellingPausedMessageDoesNotResumeItAndAdvancesToNextQueuedItem() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val m1Started = CompletableDeferred<Unit>()
            val m2Played = CompletableDeferred<Unit>()
            val pauseCount = AtomicInteger(0)
            val resumeCount = AtomicInteger(0)
            val stopCount = AtomicInteger(0)
            val startedUrls = Collections.synchronizedList(mutableListOf<String>())
            val finished = Collections.synchronizedList(mutableListOf<Pair<String, Boolean>>())
            val bothFinished = CompletableDeferred<Unit>()
            val activeStopper = java.util.concurrent.atomic.AtomicReference<(() -> Unit)?>(null)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 40L,
                onPauseActiveClip = {
                    pauseCount.incrementAndGet()
                    true
                },
                onResumeActiveClip = {
                    resumeCount.incrementAndGet()
                },
                onStopActiveClip = {
                    stopCount.incrementAndGet()
                    activeStopper.getAndSet(null)?.invoke()
                },
                onItemFinished = { id, cancelled ->
                    finished.add(id to cancelled)
                    if (finished.size == 2 && !bothFinished.isCompleted) {
                        bothFinished.complete(Unit)
                    }
                },
                playClip = { url, _, awaitGateOpen ->
                    awaitGateOpen()
                    startedUrls.add(url)
                    if (url == "/audio/m1.ogg") {
                        kotlinx.coroutines.suspendCancellableCoroutine<Unit> { cont ->
                            val done = java.util.concurrent.atomic.AtomicBoolean(false)
                            lateinit var stopper: () -> Unit
                            stopper = {
                                if (done.compareAndSet(false, true)) {
                                    activeStopper.compareAndSet(stopper, null)
                                    if (cont.isActive) cont.resumeWith(Result.success(Unit))
                                }
                            }
                            activeStopper.set(stopper)
                            cont.invokeOnCancellation { stopper() }
                            m1Started.complete(Unit)
                        }
                    } else if (url == "/audio/m2.ogg") {
                        m2Played.complete(Unit)
                    }
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            queue.enqueueMessage("m2", introAudioUrl = null, bodyAudioUrl = "/audio/m2.ogg")
            withTimeout(2_000L) { m1Started.await() }

            // User barges in -> pauses m1.
            queue.setUserSpeaking(true)
            assertEquals(1, pauseCount.get())
            assertTrue(queue.isActiveClipPaused())

            // User's barge-in utterance answers m1 -> cancelMessage("m1") stops & discards m1 while paused.
            queue.cancelMessage("m1")
            assertFalse(queue.isActiveClipPaused())
            assertEquals(1, stopCount.get())

            // User finishes speaking -> m1 MUST NOT resume; queue moves directly to m2.
            queue.setUserSpeaking(false)
            withTimeout(2_000L) { m2Played.await() }
            withTimeout(2_000L) { bothFinished.await() }

            assertEquals("Cancelled paused clip must never resume", 0, resumeCount.get())
            assertEquals(listOf("/audio/m1.ogg", "/audio/m2.ogg"), startedUrls)
            assertEquals(listOf("m1" to true, "m2" to false), finished)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun pausedClipDoesNotResumeWhileExternalMediaIsPlayingUntilMediaStops() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val m1Started = CompletableDeferred<Unit>()
            val finishM1 = CompletableDeferred<Unit>()
            val resumed = CompletableDeferred<Unit>()
            val resumeCount = AtomicInteger(0)

            val queue = TtsPlaybackQueue(
                scope = scope,
                breathDelayMs = 20L,
                mediaResumeDelayMs = 20L,
                onPauseActiveClip = { true },
                onResumeActiveClip = {
                    resumeCount.incrementAndGet()
                    if (!resumed.isCompleted) resumed.complete(Unit)
                },
                playClip = { _, _, awaitGateOpen ->
                    awaitGateOpen()
                    m1Started.complete(Unit)
                    finishM1.await()
                },
            )

            queue.enqueueMessage("m1", introAudioUrl = null, bodyAudioUrl = "/audio/m1.ogg")
            withTimeout(2_000L) { m1Started.await() }

            queue.setUserSpeaking(true)
            queue.setExternalMediaPlaying(true)
            queue.setUserSpeaking(false)

            delay(80L)
            assertEquals("Paused clip must stay held while external media is active", 0, resumeCount.get())

            queue.setExternalMediaPlaying(false)
            withTimeout(2_000L) { resumed.await() }
            assertEquals(1, resumeCount.get())

            finishM1.complete(Unit)
            queue.release()
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun pauseableClipTimeoutSuspendsCountdownWhilePausedAndResumesWithRemainingBudget() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val clock = AtomicLong(1_000L)
            val timedOut = CompletableDeferred<Unit>()
            val firstSleepStarted = CompletableDeferred<Long>()
            val secondSleepStarted = CompletableDeferred<Long>()
            val releaseSecondSleep = CompletableDeferred<Unit>()
            val sleepIndex = AtomicInteger(0)

            val timer = PauseableClipTimeout(
                scope = scope,
                totalBudgetMs = 10_000L,
                clockMs = { clock.get() },
                sleeper = { ms ->
                    when (sleepIndex.incrementAndGet()) {
                        1 -> {
                            firstSleepStarted.complete(ms)
                            // Suspend until cancelled by pause()
                            CompletableDeferred<Unit>().await()
                        }
                        else -> {
                            secondSleepStarted.complete(ms)
                            releaseSecondSleep.await()
                        }
                    }
                },
                onTimeout = {
                    if (!timedOut.isCompleted) timedOut.complete(Unit)
                },
            )

            timer.startOrResume()
            assertEquals(10_000L, withTimeout(2_000L) { firstSleepStarted.await() })

            // Play actively for 3 seconds, then pause for a 60-second user barge-in.
            clock.addAndGet(3_000L)
            timer.pause()
            assertEquals(7_000L, timer.remainingBudgetMs())

            clock.addAndGet(60_000L)
            delay(40L)
            assertFalse("Timeout must NOT fire while paused even after 60s", timedOut.isCompleted)
            assertEquals(7_000L, timer.remainingBudgetMs())

            // Resume -> re-arms with the exact 7_000ms remaining budget.
            timer.startOrResume()
            assertEquals(7_000L, withTimeout(2_000L) { secondSleepStarted.await() })

            releaseSecondSleep.complete(Unit)
            withTimeout(2_000L) { timedOut.await() }
            assertEquals(0L, timer.remainingBudgetMs())
        } finally {
            scope.cancel()
        }
    }

    private fun silenceFrame(): ShortArray = ShortArray(VadStateMachine.FRAME_SAMPLES)

    private fun speechFrame(amplitude: Double = 0.25): ShortArray {
        return ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            val angle = 2.0 * PI * 440.0 * idx / VadStateMachine.SAMPLE_RATE_HZ
            (sin(angle) * amplitude * Short.MAX_VALUE).toInt().toShort()
        }
    }
}
