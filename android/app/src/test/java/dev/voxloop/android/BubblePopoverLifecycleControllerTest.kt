package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BubblePopoverLifecycleControllerTest {

    @Test
    fun autoDismissesAfterPlaybackFinishes() {
        val controller = BubblePopoverLifecycleController()

        val shown = controller.onShowPopover(
            messageId = "m1",
            expectAudio = true,
            pausedForMedia = false,
        )
        assertEquals(PopoverTimerCommand.CANCEL, shown.timer)
        assertFalse(shown.state.isSpeaking)
        assertFalse(shown.state.audioFinished)

        val started = controller.onPlaybackStarted("m1")
        assertEquals(PopoverTimerCommand.CANCEL, started.timer)
        assertTrue(started.state.isSpeaking)
        assertFalse(started.state.audioFinished)

        val finished = controller.onPlaybackFinished("m1")
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, finished.timer)
        assertFalse(finished.state.isSpeaking)
        assertTrue(finished.state.audioFinished)

        val timeout = controller.onAutoDismissTimeout()
        assertTrue(timeout.shouldDismissView)
        assertNull(controller.activeMessageId())
    }

    @Test
    fun bodyTapNeverPinsOrCancelsAutoDismiss() {
        val controller = BubblePopoverLifecycleController()

        controller.onShowPopover(messageId = "m1", expectAudio = true, pausedForMedia = false)
        controller.onPlaybackStarted("m1")

        // Tap while speaking must not prevent auto-dismiss once audio finishes.
        val tapDuringSpeech = controller.onBodyClicked()
        assertEquals(PopoverTimerCommand.NONE, tapDuringSpeech.timer)
        assertFalse(tapDuringSpeech.shouldDismissView)

        val finished = controller.onPlaybackFinished("m1")
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, finished.timer)

        // Tap after audio finishes must not cancel the 2-second countdown.
        val tapAfterFinish = controller.onBodyClicked()
        assertEquals(PopoverTimerCommand.NONE, tapAfterFinish.timer)
        assertFalse(tapAfterFinish.shouldDismissView)

        val timeout = controller.onAutoDismissTimeout()
        assertTrue(timeout.shouldDismissView)
        assertNull(controller.activeMessageId())
    }

    @Test
    fun linkTapDismissesPopoverInsteadOfPinning() {
        val controller = BubblePopoverLifecycleController()

        controller.onShowPopover(messageId = "m1", expectAudio = true, pausedForMedia = false)
        controller.onPlaybackStarted("m1")

        val linkClick = controller.onLinkClicked()
        assertTrue(linkClick.shouldDismissView)
        assertEquals(PopoverTimerCommand.CANCEL, linkClick.timer)
        assertNull(controller.activeMessageId())
    }

    @Test
    fun finishBeforeShowRaceImmediatelySchedulesAutoDismiss() {
        val controller = BubblePopoverLifecycleController()

        // Audio finished before main-thread showReplyPopover executed.
        val earlyFinish = controller.onPlaybackFinished("m1")
        assertEquals(PopoverTimerCommand.NONE, earlyFinish.timer)

        val lateShow = controller.onShowPopover(
            messageId = "m1",
            expectAudio = true,
            pausedForMedia = true,
        )
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, lateShow.timer)
        assertTrue(lateShow.state.audioFinished)
        assertFalse(lateShow.state.isSpeaking)
        assertFalse(lateShow.state.pausedForMedia)

        val timeout = controller.onAutoDismissTimeout()
        assertTrue(timeout.shouldDismissView)
        assertNull(controller.activeMessageId())
    }

    @Test
    fun startBeforeShowRaceMarksPopoverSpeakingAndAutoDismissesOnFinish() {
        val controller = BubblePopoverLifecycleController()

        controller.onPlaybackStarted("m1")
        val shown = controller.onShowPopover(
            messageId = "m1",
            expectAudio = true,
            pausedForMedia = true,
        )
        assertEquals(PopoverTimerCommand.CANCEL, shown.timer)
        assertTrue(shown.state.isSpeaking)
        assertFalse(shown.state.pausedForMedia)
        assertFalse(shown.state.audioFinished)

        val finished = controller.onPlaybackFinished("m1")
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, finished.timer)
        assertTrue(finished.state.audioFinished)
    }

    @Test
    fun queuedSecondMessageCancelsPriorAutoDismissAndResistsStaleTimeout() {
        val controller = BubblePopoverLifecycleController()

        controller.onShowPopover(messageId = "m1", expectAudio = true, pausedForMedia = false)
        controller.onPlaybackStarted("m1")
        val m1Finished = controller.onPlaybackFinished("m1")
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, m1Finished.timer)

        // m2 begins before m1's 2-second grace window expires.
        val m2Shown = controller.onShowPopover(
            messageId = "m2",
            expectAudio = true,
            pausedForMedia = false,
        )
        assertEquals(PopoverTimerCommand.CANCEL, m2Shown.timer)
        assertEquals("m2", controller.activeMessageId())

        // Even if a stale timeout fires while m2 is active, m2 must stay visible until m2 finishes.
        val staleTimeout = controller.onAutoDismissTimeout()
        assertFalse(staleTimeout.shouldDismissView)
        assertEquals("m2", controller.activeMessageId())

        val m2Finished = controller.onPlaybackFinished("m2")
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, m2Finished.timer)
        assertTrue(controller.onAutoDismissTimeout().shouldDismissView)
        assertNull(controller.activeMessageId())
    }

    @Test
    fun nonAudioPopoverSchedulesAutoDismissImmediately() {
        val controller = BubblePopoverLifecycleController()

        val shown = controller.onShowPopover(
            messageId = "m1",
            expectAudio = false,
            pausedForMedia = false,
        )
        assertEquals(PopoverTimerCommand.SCHEDULE_AUTO_DISMISS, shown.timer)
        assertTrue(shown.state.audioFinished)

        assertTrue(controller.onAutoDismissTimeout().shouldDismissView)
    }
}
