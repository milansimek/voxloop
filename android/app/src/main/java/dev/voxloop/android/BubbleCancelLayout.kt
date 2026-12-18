package dev.voxloop.android

import kotlin.math.hypot

data class BubbleCancelPlacement(
    val x: Int,
    val y: Int,
    val side: BubblePopoverAnchorSide,
)

/**
 * Pure Kotlin geometry & hit-test calculator for anchoring the circular 44dp Cancel (`×`) and
 * Camera (`📷`) overlay buttons cleanly beside the floating PTT bubble during manual recording.
 */
object BubbleCancelLayout {

    const val BUTTON_SIZE_DP = 44f
    const val GAP_DP = 10f
    const val CAMERA_GAP_DP = 8f
    const val TOUCH_SLOP_DP = 16f

    fun computePlacement(
        screenWidthPx: Int,
        screenHeightPx: Int,
        safeLeftPx: Int,
        safeTopPx: Int,
        safeRightPx: Int,
        safeBottomPx: Int,
        bubbleX: Int,
        bubbleY: Int,
        bubbleSizePx: Int,
        cancelSizePx: Int,
        gapPx: Int,
    ): BubbleCancelPlacement {
        val effectiveSize = cancelSizePx.coerceAtLeast(1)
        val bubbleCenterX = bubbleX + bubbleSizePx / 2
        val side = if (bubbleCenterX < screenWidthPx / 2) {
            BubblePopoverAnchorSide.RIGHT
        } else {
            BubblePopoverAnchorSide.LEFT
        }

        val desiredX = when (side) {
            BubblePopoverAnchorSide.RIGHT -> bubbleX + bubbleSizePx + gapPx
            BubblePopoverAnchorSide.LEFT -> bubbleX - gapPx - effectiveSize
        }

        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveSize).coerceAtLeast(minX)
        val clampedX = desiredX.coerceIn(minX, maxX)

        val desiredY = bubbleY + (bubbleSizePx - effectiveSize) / 2
        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveSize).coerceAtLeast(minY)
        val clampedY = desiredY.coerceIn(minY, maxY)

        return BubbleCancelPlacement(
            x = clampedX,
            y = clampedY,
            side = side,
        )
    }

    /**
     * Places the circular 44dp Camera (`📷`) button cleanly beside [cancelPlacement] on the
     * inward side with [gapPx] spacing. If the horizontal safe region is too narrow to fit
     * side-by-side without overlapping the cancel circle, falls back to stacking vertically
     * above (or below) the cancel circle within safe screen bounds.
     */
    fun computeCameraPlacement(
        safeLeftPx: Int,
        safeTopPx: Int,
        safeRightPx: Int,
        safeBottomPx: Int,
        cancelPlacement: BubbleCancelPlacement,
        cancelSizePx: Int,
        cameraSizePx: Int = cancelSizePx,
        gapPx: Int,
    ): BubbleCancelPlacement {
        val effectiveCancelSize = cancelSizePx.coerceAtLeast(1)
        val effectiveCameraSize = cameraSizePx.coerceAtLeast(1)
        val effectiveGap = gapPx.coerceAtLeast(0)

        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveCameraSize).coerceAtLeast(minX)
        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveCameraSize).coerceAtLeast(minY)

        val desiredX = when (cancelPlacement.side) {
            BubblePopoverAnchorSide.RIGHT -> cancelPlacement.x + effectiveCancelSize + effectiveGap
            BubblePopoverAnchorSide.LEFT -> cancelPlacement.x - effectiveGap - effectiveCameraSize
        }
        val alignedY = (cancelPlacement.y + (effectiveCancelSize - effectiveCameraSize) / 2)
            .coerceIn(minY, maxY)

        val fitsHorizontally = when (cancelPlacement.side) {
            BubblePopoverAnchorSide.RIGHT -> desiredX <= maxX
            BubblePopoverAnchorSide.LEFT -> desiredX >= minX
        }
        if (fitsHorizontally) {
            return BubbleCancelPlacement(
                x = desiredX,
                y = alignedY,
                side = cancelPlacement.side,
            )
        }

        // Ultra-narrow viewport fallback: stack vertically aligned with cancel without overlapping.
        val stackedX = cancelPlacement.x.coerceIn(minX, maxX)
        val aboveY = cancelPlacement.y - effectiveGap - effectiveCameraSize
        if (aboveY >= minY) {
            return BubbleCancelPlacement(
                x = stackedX,
                y = aboveY,
                side = cancelPlacement.side,
            )
        }
        val belowY = cancelPlacement.y + effectiveCancelSize + effectiveGap
        if (belowY <= maxY) {
            return BubbleCancelPlacement(
                x = stackedX,
                y = belowY,
                side = cancelPlacement.side,
            )
        }

        return BubbleCancelPlacement(
            x = desiredX.coerceIn(minX, maxX),
            y = alignedY,
            side = cancelPlacement.side,
        )
    }

    fun isPointInsideCancelTarget(
        rawX: Float,
        rawY: Float,
        cancelX: Int,
        cancelY: Int,
        cancelSizePx: Int,
        extraSlopPx: Float,
    ): Boolean {
        if (cancelSizePx <= 0) return false
        val radius = cancelSizePx / 2f
        val centerX = cancelX + radius
        val centerY = cancelY + radius
        val hitRadius = radius + extraSlopPx.coerceAtLeast(0f)
        val dist = hypot((rawX - centerX).toDouble(), (rawY - centerY).toDouble()).toFloat()
        return dist <= hitRadius
    }
}
