package dev.voxloop.android

import kotlin.math.hypot

enum class BubbleRecordingCommand {
    NONE,
    START,
    STOP_AND_SEND,
}

enum class BubbleDragCommand {
    NONE,
    START_AND_MOVE,
    MOVE,
    FINISH_AND_SNAP,
}

data class BubbleGestureResult(
    val recording: BubbleRecordingCommand = BubbleRecordingCommand.NONE,
    val drag: BubbleDragCommand = BubbleDragCommand.NONE,
)

data class BubblePosition(
    val x: Int,
    val y: Int,
    val snapRight: Boolean,
)

/**
 * Pure Kotlin touch-gesture classifier for the floating PTT bubble:
 * - Quick tap (< [tapMaxDurationMs] and movement <= [touchSlopPx]): toggles manual recording
 *   START when idle, or STOP_AND_SEND when already recording.
 * - Drag (movement > [touchSlopPx]): moves the bubble smoothly without starting or stopping
 *   recording, and snaps cleanly to the nearest left/right screen edge on release.
 * - Long press (>= [tapMaxDurationMs] without moving): does nothing (never accidentally
 *   triggers recording while holding to reposition the bubble).
 */
class BubbleGestureController(
    private val touchSlopPx: Float,
    val tapMaxDurationMs: Long = DEFAULT_TAP_MAX_DURATION_MS,
) {
    private var active = false
    private var downX = 0f
    private var downY = 0f
    private var downTimeMs = 0L
    private var startedWhileRecording = false
    private var dragging = false

    val isDragging: Boolean get() = dragging

    fun onDown(
        rawX: Float,
        rawY: Float,
        nowMs: Long,
        isAlreadyRecording: Boolean,
    ): BubbleGestureResult {
        active = true
        downX = rawX
        downY = rawY
        downTimeMs = nowMs
        startedWhileRecording = isAlreadyRecording
        dragging = false
        return BubbleGestureResult()
    }

    fun onMove(rawX: Float, rawY: Float): BubbleGestureResult {
        if (!active) return BubbleGestureResult()
        if (dragging) {
            return BubbleGestureResult(drag = BubbleDragCommand.MOVE)
        }
        val dist = hypot((rawX - downX).toDouble(), (rawY - downY).toDouble()).toFloat()
        if (dist > touchSlopPx) {
            dragging = true
            return BubbleGestureResult(drag = BubbleDragCommand.START_AND_MOVE)
        }
        return BubbleGestureResult()
    }

    fun onUp(nowMs: Long): BubbleGestureResult {
        if (!active) return BubbleGestureResult()
        active = false

        if (dragging) {
            dragging = false
            return BubbleGestureResult(drag = BubbleDragCommand.FINISH_AND_SNAP)
        }

        val elapsedMs = (nowMs - downTimeMs).coerceAtLeast(0L)
        if (elapsedMs >= tapMaxDurationMs) {
            return BubbleGestureResult()
        }

        val recCmd = if (startedWhileRecording) {
            BubbleRecordingCommand.STOP_AND_SEND
        } else {
            BubbleRecordingCommand.START
        }
        return BubbleGestureResult(recording = recCmd)
    }

    fun onCancel(): BubbleGestureResult {
        if (!active) return BubbleGestureResult()
        active = false
        val dragCmd = if (dragging) BubbleDragCommand.FINISH_AND_SNAP else BubbleDragCommand.NONE
        dragging = false
        return BubbleGestureResult(drag = dragCmd)
    }

    companion object {
        const val DEFAULT_TOUCH_SLOP_DP = 14f
        const val DEFAULT_TAP_MAX_DURATION_MS = 400L
    }
}

object BubbleEdgeSnap {
    fun snapToEdge(
        currentX: Int,
        currentY: Int,
        windowSizePx: Int,
        screenWidthPx: Int,
        screenHeightPx: Int,
        edgeMarginPx: Int,
        topInsetPx: Int = 0,
        bottomInsetPx: Int = 0,
    ): BubblePosition {
        val centerX = currentX + windowSizePx / 2
        val snapRight = centerX >= screenWidthPx / 2
        return clampForEdge(
            snapRight = snapRight,
            desiredY = currentY,
            windowSizePx = windowSizePx,
            screenWidthPx = screenWidthPx,
            screenHeightPx = screenHeightPx,
            edgeMarginPx = edgeMarginPx,
            topInsetPx = topInsetPx,
            bottomInsetPx = bottomInsetPx,
        )
    }

    fun clampForEdge(
        snapRight: Boolean,
        desiredY: Int,
        windowSizePx: Int,
        screenWidthPx: Int,
        screenHeightPx: Int,
        edgeMarginPx: Int,
        topInsetPx: Int = 0,
        bottomInsetPx: Int = 0,
    ): BubblePosition {
        val minX = edgeMarginPx.coerceAtLeast(0)
        val maxX = (screenWidthPx - windowSizePx - edgeMarginPx).coerceAtLeast(minX)
        val snappedX = if (snapRight) maxX else minX

        val minY = (topInsetPx + edgeMarginPx).coerceAtLeast(0)
        val maxY = (screenHeightPx - windowSizePx - bottomInsetPx - edgeMarginPx).coerceAtLeast(minY)
        val clampedY = desiredY.coerceIn(minY, maxY)

        return BubblePosition(x = snappedX, y = clampedY, snapRight = snapRight)
    }

    fun clampDuringDrag(
        rawWindowX: Int,
        rawWindowY: Int,
        windowSizePx: Int,
        screenWidthPx: Int,
        screenHeightPx: Int,
        topInsetPx: Int = 0,
        bottomInsetPx: Int = 0,
    ): Pair<Int, Int> {
        val maxX = (screenWidthPx - windowSizePx).coerceAtLeast(0)
        val minY = topInsetPx.coerceAtLeast(0)
        val maxY = (screenHeightPx - windowSizePx - bottomInsetPx).coerceAtLeast(minY)
        return rawWindowX.coerceIn(0, maxX) to rawWindowY.coerceIn(minY, maxY)
    }
}
