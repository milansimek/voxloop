package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BubblePopoverLayoutTest {

    // 3x density (xxhdpi): 10dp = 30px, 32dp = 96px, 296dp = 888px, 58dp = 174px
    private val gapPx = 30
    private val reservedHorizontalPx = 96
    private val maxPreferredWidthPx = 888
    private val bubbleSizePx = 174

    @Test
    fun leftEdgeBubblePlacesPopoverOnRight() {
        val placement = BubblePopoverLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = 36,
            bubbleY = 1200,
            bubbleSizePx = bubbleSizePx,
            popoverWidthPx = 700,
            popoverHeightPx = 240,
            gapPx = gapPx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
        )

        assertEquals(BubblePopoverAnchorSide.RIGHT, placement.side)
        assertEquals(36 + bubbleSizePx + gapPx, placement.x)
        // Vertically centered on bubble: bubbleCenterY = 1287, popoverHeight/2 = 120 -> 1167
        assertEquals(1167, placement.y)
        assertEquals(810, placement.maxWidthPx) // min(888, 1080 - 174 - 96 = 810)
    }

    @Test
    fun rightEdgeBubblePlacesPopoverOnLeft() {
        val bubbleX = 1080 - 36 - bubbleSizePx // 870
        val placement = BubblePopoverLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = 1400,
            bubbleSizePx = bubbleSizePx,
            popoverWidthPx = 680,
            popoverHeightPx = 200,
            gapPx = gapPx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
        )

        assertEquals(BubblePopoverAnchorSide.LEFT, placement.side)
        assertEquals(bubbleX - gapPx - 680, placement.x)
        assertEquals(1400 + bubbleSizePx / 2 - 100, placement.y)
    }

    @Test
    fun clampsTopAndBottomWithinSafeInsets() {
        val topPlacement = BubblePopoverLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 110,
            safeRightPx = 1056,
            safeBottomPx = 2240,
            bubbleX = 36,
            bubbleY = 95,
            bubbleSizePx = bubbleSizePx,
            popoverWidthPx = 640,
            popoverHeightPx = 420,
            gapPx = gapPx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
        )
        assertEquals(110, topPlacement.y)

        val bottomPlacement = BubblePopoverLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 110,
            safeRightPx = 1056,
            safeBottomPx = 2240,
            bubbleX = 870,
            bubbleY = 2080,
            bubbleSizePx = bubbleSizePx,
            popoverWidthPx = 640,
            popoverHeightPx = 420,
            gapPx = gapPx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
        )
        assertEquals(2240 - 420, bottomPlacement.y)
    }

    @Test
    fun clampsWidthAndHorizontalPositionOnNarrowScreens() {
        // Narrow 720px screen with large requested popover width (888px)
        val placement = BubblePopoverLayout.computePlacement(
            screenWidthPx = 720,
            screenHeightPx = 1440,
            safeLeftPx = 24,
            safeTopPx = 80,
            safeRightPx = 696,
            safeBottomPx = 1360,
            bubbleX = 520,
            bubbleY = 700,
            bubbleSizePx = 174,
            popoverWidthPx = 888,
            popoverHeightPx = 260,
            gapPx = gapPx,
            maxPreferredWidthPx = maxPreferredWidthPx,
            reservedHorizontalPx = reservedHorizontalPx,
        )

        // maxWidth = min(888, 720 - 174 - 96 = 450)
        assertEquals(450, placement.maxWidthPx)
        assertEquals(BubblePopoverAnchorSide.LEFT, placement.side)
        assertTrue("Popover X (${placement.x}) must stay >= safeLeft (24)", placement.x >= 24)
        assertTrue(
            "Popover right edge (${placement.x + placement.maxWidthPx}) must stay <= safeRight (696)",
            placement.x + placement.maxWidthPx <= 696,
        )
    }
}
