package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FloatingPttBubbleTest {

    private val touchSlopPx = 42f // 14dp @ xxhdpi (3x)

    @Test
    fun quickTapWhenIdleStartsToggleRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        val down = controller.onDown(rawX = 500f, rawY = 800f, nowMs = 1_000L, isAlreadyRecording = false)
        assertEquals(BubbleRecordingCommand.NONE, down.recording)
        assertEquals(BubbleDragCommand.NONE, down.drag)

        // Small jitter well under 14dp slop does not trigger drag
        val move = controller.onMove(rawX = 506f, rawY = 804f)
        assertEquals(BubbleDragCommand.NONE, move.drag)
        assertEquals(BubbleRecordingCommand.NONE, move.recording)
        assertFalse(controller.isDragging)

        // Released at 110ms (< 400ms tap threshold) -> start toggle recording
        val up = controller.onUp(nowMs = 1_110L)
        assertEquals(BubbleRecordingCommand.START, up.recording)
        assertEquals(BubbleDragCommand.NONE, up.drag)
    }

    @Test
    fun tapWhileRecordingStopsAndSendsImmediately() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        val down = controller.onDown(rawX = 500f, rawY = 800f, nowMs = 5_000L, isAlreadyRecording = true)
        assertEquals(BubbleRecordingCommand.NONE, down.recording)

        val up = controller.onUp(nowMs = 5_120L)
        assertEquals(BubbleRecordingCommand.STOP_AND_SEND, up.recording)
        assertEquals(BubbleDragCommand.NONE, up.drag)
    }

    @Test
    fun longPressWithoutMovingNeverStartsRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        controller.onDown(rawX = 300f, rawY = 900f, nowMs = 10_000L, isAlreadyRecording = false)

        // Small jitter within touchSlop while holding still
        val jitter = controller.onMove(rawX = 305f, rawY = 905f)
        assertEquals(BubbleDragCommand.NONE, jitter.drag)
        assertEquals(BubbleRecordingCommand.NONE, jitter.recording)

        // Released at >= 400ms without moving -> does nothing (no accidental recording)
        val up = controller.onUp(nowMs = 10_400L)
        assertEquals(BubbleRecordingCommand.NONE, up.recording)
        assertEquals(BubbleDragCommand.NONE, up.drag)
    }

    @Test
    fun longPressThenDragMovesAndSnapsWithoutRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        controller.onDown(rawX = 900f, rawY = 600f, nowMs = 1_000L, isAlreadyRecording = false)

        // Move > 42px triggers drag without ever starting recording
        val startDrag = controller.onMove(rawX = 840f, rawY = 610f)
        assertEquals(BubbleDragCommand.START_AND_MOVE, startDrag.drag)
        assertEquals(BubbleRecordingCommand.NONE, startDrag.recording)
        assertTrue(controller.isDragging)

        val contDrag = controller.onMove(rawX = 200f, rawY = 500f)
        assertEquals(BubbleDragCommand.MOVE, contDrag.drag)
        assertEquals(BubbleRecordingCommand.NONE, contDrag.recording)

        val up = controller.onUp(nowMs = 2_100L)
        assertEquals(BubbleDragCommand.FINISH_AND_SNAP, up.drag)
        assertEquals(BubbleRecordingCommand.NONE, up.recording)
        assertFalse(controller.isDragging)
    }

    @Test
    fun quickDragMovesAndSnapsWithoutStartingRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        controller.onDown(rawX = 900f, rawY = 600f, nowMs = 1_000L, isAlreadyRecording = false)
        val drag = controller.onMove(rawX = 800f, rawY = 600f)
        assertEquals(BubbleDragCommand.START_AND_MOVE, drag.drag)
        assertEquals(BubbleRecordingCommand.NONE, drag.recording)

        // Even if released quickly (< 400ms), a drag never starts recording
        val up = controller.onUp(nowMs = 1_150L)
        assertEquals(BubbleDragCommand.FINISH_AND_SNAP, up.drag)
        assertEquals(BubbleRecordingCommand.NONE, up.recording)
    }

    @Test
    fun dragWhileAlreadyRecordingRepositionsWithoutStoppingRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        controller.onDown(rawX = 900f, rawY = 600f, nowMs = 2_000L, isAlreadyRecording = true)
        val drag = controller.onMove(rawX = 750f, rawY = 400f)
        assertEquals(BubbleDragCommand.START_AND_MOVE, drag.drag)
        assertEquals(BubbleRecordingCommand.NONE, drag.recording)

        val up = controller.onUp(nowMs = 2_400L)
        assertEquals(BubbleDragCommand.FINISH_AND_SNAP, up.drag)
        assertEquals(BubbleRecordingCommand.NONE, up.recording)
    }

    @Test
    fun systemCancelDuringDragFinishesSnapWithoutRecording() {
        val controller = BubbleGestureController(touchSlopPx = touchSlopPx)

        controller.onDown(rawX = 400f, rawY = 400f, nowMs = 1_000L, isAlreadyRecording = false)
        controller.onMove(rawX = 250f, rawY = 400f)

        val cancel = controller.onCancel()
        assertEquals(BubbleRecordingCommand.NONE, cancel.recording)
        assertEquals(BubbleDragCommand.FINISH_AND_SNAP, cancel.drag)
        assertFalse(controller.isDragging)
    }

    @Test
    fun edgeSnapChoosesNearestSideAndClampsVerticalBounds() {
        val screenW = 1080
        val screenH = 2400
        val winSize = 198
        val margin = 24
        val topInset = 90
        val bottomInset = 120

        // Released near left half -> snaps to left edge
        val left = BubbleEdgeSnap.snapToEdge(
            currentX = 200,
            currentY = 1200,
            windowSizePx = winSize,
            screenWidthPx = screenW,
            screenHeightPx = screenH,
            edgeMarginPx = margin,
            topInsetPx = topInset,
            bottomInsetPx = bottomInset,
        )
        assertFalse(left.snapRight)
        assertEquals(margin, left.x)
        assertEquals(1200, left.y)

        // Released near right half and above status bar -> snaps to right edge & clamps Y
        val rightTop = BubbleEdgeSnap.snapToEdge(
            currentX = 700,
            currentY = 10,
            windowSizePx = winSize,
            screenWidthPx = screenW,
            screenHeightPx = screenH,
            edgeMarginPx = margin,
            topInsetPx = topInset,
            bottomInsetPx = bottomInset,
        )
        assertTrue(rightTop.snapRight)
        assertEquals(screenW - winSize - margin, rightTop.x)
        assertEquals(topInset + margin, rightTop.y)

        // Released below nav bar -> clamps Y above bottom inset + margin
        val rightBottom = BubbleEdgeSnap.snapToEdge(
            currentX = 800,
            currentY = 2350,
            windowSizePx = winSize,
            screenWidthPx = screenW,
            screenHeightPx = screenH,
            edgeMarginPx = margin,
            topInsetPx = topInset,
            bottomInsetPx = bottomInset,
        )
        assertTrue(rightBottom.snapRight)
        assertEquals(screenH - winSize - bottomInset - margin, rightBottom.y)
    }

    @Test
    fun manualPttAudioPolicyIgnoresAccidentalTapsShorterThan250ms() {
        // 16 kHz * 0.25s = 4000 samples
        assertFalse(ManualPttAudioPolicy.shouldSendCapturedPcm(0))
        assertFalse(ManualPttAudioPolicy.shouldSendCapturedPcm(3_999))
        assertTrue(ManualPttAudioPolicy.shouldSendCapturedPcm(4_000))
        assertTrue(ManualPttAudioPolicy.shouldSendCapturedPcm(16_000))
    }
}
