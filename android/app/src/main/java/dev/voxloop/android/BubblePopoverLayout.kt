package dev.voxloop.android

import kotlin.math.min

enum class BubblePopoverAnchorSide {
    LEFT,
    RIGHT,
}

data class BubblePopoverPlacement(
    val x: Int,
    val y: Int,
    val maxWidthPx: Int,
    val side: BubblePopoverAnchorSide,
)

data class BubblePopoverLink(
    val label: String,
    val url: String,
)

data class BubblePopoverMessage(
    val messageId: String,
    val senderLabel: String,
    val spokenText: String,
    val links: List<BubblePopoverLink> = emptyList(),
    val pausedForMedia: Boolean = false,
)

/**
 * Pure Kotlin geometry calculator for anchoring the reply text popover cleanly beside the
 * floating PTT bubble without ever clipping off-screen.
 */
object BubblePopoverLayout {

    const val MAX_WIDTH_DP = 296f
    const val RESERVED_HORIZONTAL_DP = 32f
    const val GAP_DP = 10f
    const val MAX_BODY_HEIGHT_DP = 220f
    const val AUTO_DISMISS_MS = 10_000L

    fun computeMaxWidthPx(
        screenWidthPx: Int,
        bubbleSizePx: Int,
        maxPreferredWidthPx: Int,
        reservedHorizontalPx: Int,
        safeLeftPx: Int = 0,
        safeRightPx: Int = screenWidthPx,
    ): Int {
        val safeWidth = (safeRightPx - safeLeftPx).coerceAtLeast(1)
        val besideBubbleBudget = (screenWidthPx - bubbleSizePx - reservedHorizontalPx).coerceAtLeast(1)
        return min(maxPreferredWidthPx.coerceAtLeast(1), min(besideBubbleBudget, safeWidth))
    }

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
        popoverWidthPx: Int,
        popoverHeightPx: Int,
        gapPx: Int,
        maxPreferredWidthPx: Int,
        reservedHorizontalPx: Int,
    ): BubblePopoverPlacement {
        val maxWidthPx = computeMaxWidthPx(
            screenWidthPx = screenWidthPx,
            bubbleSizePx = bubbleSizePx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
            safeLeftPx = safeLeftPx,
            safeRightPx = safeRightPx,
        )
        val effectiveWidth = popoverWidthPx.coerceIn(1, maxWidthPx)
        val effectiveHeight = popoverHeightPx.coerceAtLeast(1)

        val bubbleCenterX = bubbleX + bubbleSizePx / 2
        val side = if (bubbleCenterX < screenWidthPx / 2) {
            BubblePopoverAnchorSide.RIGHT
        } else {
            BubblePopoverAnchorSide.LEFT
        }

        val desiredX = when (side) {
            BubblePopoverAnchorSide.RIGHT -> bubbleX + bubbleSizePx + gapPx
            BubblePopoverAnchorSide.LEFT -> bubbleX - gapPx - effectiveWidth
        }

        val minX = safeLeftPx.coerceAtLeast(0)
        val maxX = (safeRightPx - effectiveWidth).coerceAtLeast(minX)
        val clampedX = desiredX.coerceIn(minX, maxX)

        val bubbleCenterY = bubbleY + bubbleSizePx / 2
        val desiredY = bubbleCenterY - effectiveHeight / 2
        val minY = safeTopPx.coerceAtLeast(0)
        val maxY = (safeBottomPx - effectiveHeight).coerceAtLeast(minY)
        val clampedY = desiredY.coerceIn(minY, maxY)

        return BubblePopoverPlacement(
            x = clampedX,
            y = clampedY,
            maxWidthPx = maxWidthPx,
            side = side,
        )
    }
}
