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
     * Places the circular 44dp Cancel (`×`) button centered horizontally directly below the
     * floating bubble (`bubbleY + bubbleSizePx + gapPx`), keeping the horizontal side free for
     * the reply popover. Only when placing below would exceed [safeBottomPx], flips cleanly above
     * the bubble (`bubbleY - cancelSizePx - gapPx`), clamped inside safe bounds.
     */
    fun computeBelowPlacement(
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
        val effectiveGap = gapPx.coerceAtLeast(0)
        val bubbleCenterX = bubbleX + bubbleSizePx / 2
        val side = if (bubbleCenterX < screenWidthPx / 2) {
            BubblePopoverAnchorSide.RIGHT
        } else {
            BubblePopoverAnchorSide.LEFT
        }

        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveSize).coerceAtLeast(minX)
        val desiredX = bubbleX + (bubbleSizePx - effectiveSize) / 2
        val clampedX = desiredX.coerceIn(minX, maxX)

        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveSize).coerceAtLeast(minY)
        val belowY = bubbleY + bubbleSizePx + effectiveGap
        val aboveY = bubbleY - effectiveSize - effectiveGap
        val chosenY = if (belowY + effectiveSize <= safeBottomPx) {
            belowY.coerceIn(minY, maxY)
        } else {
            aboveY.coerceIn(minY, maxY)
        }

        return BubbleCancelPlacement(
            x = clampedX,
            y = chosenY,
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

data class BubbleQuickPickPlacement(
    val x: Int,
    val y: Int,
    val alignRight: Boolean,
)

/**
 * Pure Kotlin geometry calculator for anchoring the Recent-3 Quick-Pick Target Strip
 * cleanly above (or below if near the top edge) the floating PTT bubble and its action
 * buttons without clipping off-screen or overlapping the Cancel/Camera controls.
 */
object BubbleQuickPickLayout {

    const val GAP_DP = 10f
    const val CHIP_SPACING_DP = 6f
    const val MAX_CHIP_WIDTH_DP = 184f

    fun computePlacement(
        screenWidthPx: Int,
        safeLeftPx: Int,
        safeTopPx: Int,
        safeRightPx: Int,
        safeBottomPx: Int,
        bubbleX: Int,
        bubbleY: Int,
        bubbleSizePx: Int,
        stripWidthPx: Int,
        stripHeightPx: Int,
        gapPx: Int,
        occupiedTopPx: Int = bubbleY,
        occupiedBottomPx: Int = bubbleY + bubbleSizePx,
    ): BubbleQuickPickPlacement {
        val effectiveWidth = stripWidthPx.coerceAtLeast(1)
        val effectiveHeight = stripHeightPx.coerceAtLeast(1)
        val effectiveGap = gapPx.coerceAtLeast(0)

        val bubbleCenterX = bubbleX + bubbleSizePx / 2
        val alignRight = bubbleCenterX >= screenWidthPx / 2

        val desiredX = if (alignRight) {
            bubbleX + bubbleSizePx - effectiveWidth
        } else {
            bubbleX
        }
        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveWidth).coerceAtLeast(minX)
        val clampedX = desiredX.coerceIn(minX, maxX)

        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveHeight).coerceAtLeast(minY)
        val aboveY = occupiedTopPx - effectiveGap - effectiveHeight
        val belowY = occupiedBottomPx + effectiveGap

        val chosenY = when {
            aboveY >= minY -> aboveY
            belowY <= maxY -> belowY
            else -> aboveY.coerceIn(minY, maxY)
        }

        return BubbleQuickPickPlacement(
            x = clampedX,
            y = chosenY,
            alignRight = alignRight,
        )
    }
}
