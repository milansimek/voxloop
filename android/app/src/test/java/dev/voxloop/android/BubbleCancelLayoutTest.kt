package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BubbleCancelLayoutTest {

    // 3x density (xxhdpi): 58dp = 174px, 44dp = 132px, 10dp = 30px, 8dp = 24px, 16dp = 48px
    private val bubbleSizePx = 174
    private val cancelSizePx = 132
    private val gapPx = 30
    private val cameraGapPx = 24
    private val slopPx = 48f

    @Test
    fun leftEdgeBubblePlacesCancelCircleOnRightVerticallyCentered() {
        val placement = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = 36,
            bubbleY = 1200,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )

        assertEquals(BubblePopoverAnchorSide.RIGHT, placement.side)
        assertEquals(36 + bubbleSizePx + gapPx, placement.x)
        assertEquals(1200 + (bubbleSizePx - cancelSizePx) / 2, placement.y)
    }

    @Test
    fun rightEdgeBubblePlacesCancelCircleOnLeftVerticallyCentered() {
        val bubbleX = 1080 - 36 - bubbleSizePx // 870
        val placement = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = 1400,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )

        assertEquals(BubblePopoverAnchorSide.LEFT, placement.side)
        assertEquals(bubbleX - gapPx - cancelSizePx, placement.x)
        assertEquals(1400 + (bubbleSizePx - cancelSizePx) / 2, placement.y)
    }

    @Test
    fun clampsWithinSafeScreenInsets() {
        val topLeftClamped = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 40,
            safeTopPx = 120,
            safeRightPx = 1040,
            safeBottomPx = 2240,
            bubbleX = 100,
            bubbleY = 60,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(120, topLeftClamped.y)

        val bottomClamped = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 40,
            safeTopPx = 120,
            safeRightPx = 1040,
            safeBottomPx = 2240,
            bubbleX = 870,
            bubbleY = 2180,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(2240 - cancelSizePx, bottomClamped.y)

        // Tight horizontal safe area forces clamping inside [safeLeft, safeRight - cancelSize]
        val rightEdgeClamped = BubbleCancelLayout.computePlacement(
            screenWidthPx = 400,
            screenHeightPx = 1000,
            safeLeftPx = 24,
            safeTopPx = 80,
            safeRightPx = 376,
            safeBottomPx = 920,
            bubbleX = 100,
            bubbleY = 500,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(BubblePopoverAnchorSide.RIGHT, rightEdgeClamped.side)
        assertEquals(376 - cancelSizePx, rightEdgeClamped.x)

        val leftEdgeClamped = BubbleCancelLayout.computePlacement(
            screenWidthPx = 400,
            screenHeightPx = 1000,
            safeLeftPx = 24,
            safeTopPx = 80,
            safeRightPx = 376,
            safeBottomPx = 920,
            bubbleX = 120,
            bubbleY = 500,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(BubblePopoverAnchorSide.LEFT, leftEdgeClamped.side)
        assertEquals(24, leftEdgeClamped.x)
    }

    @Test
    fun hitTestMatchesInsideCircleInsideSlopRingAndRejectsOutsideSlop() {
        val cancelX = 708
        val cancelY = 1421
        val centerX = cancelX + cancelSizePx / 2f // 774f
        val centerY = cancelY + cancelSizePx / 2f // 1487f
        val radius = cancelSizePx / 2f // 66f

        // Center and inside circle rim
        assertTrue(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX,
                rawY = centerY,
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )
        assertTrue(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX + radius - 2f,
                rawY = centerY,
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )

        // Inside generous 16dp slop ring (radius + 40px <= radius + 48px)
        assertTrue(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX + radius + 40f,
                rawY = centerY,
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )

        // Exact boundary of slop ring
        assertTrue(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX,
                rawY = centerY - (radius + slopPx),
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )

        // Outside slop ring (even diagonally)
        assertFalse(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX + radius + slopPx + 1f,
                rawY = centerY,
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )
        assertFalse(
            BubbleCancelLayout.isPointInsideCancelTarget(
                rawX = centerX + 90f,
                rawY = centerY + 90f, // hypot = 127.3 > 114
                cancelX = cancelX,
                cancelY = cancelY,
                cancelSizePx = cancelSizePx,
                extraSlopPx = slopPx,
            ),
        )
    }

    @Test
    fun leftHalfBubblePlacesCameraInwardRightOfCancelWithZeroOverlap() {
        val cancel = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = 36,
            bubbleY = 1200,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        val camera = BubbleCancelLayout.computeCameraPlacement(
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            cancelPlacement = cancel,
            cancelSizePx = cancelSizePx,
            cameraSizePx = cancelSizePx,
            gapPx = cameraGapPx,
        )

        assertEquals(BubblePopoverAnchorSide.RIGHT, camera.side)
        assertEquals(cancel.x + cancelSizePx + cameraGapPx, camera.x)
        assertEquals(cancel.y, camera.y)
        assertTrue(camera.x >= cancel.x + cancelSizePx)
        assertTrue(camera.x + cancelSizePx <= 1056)
    }

    @Test
    fun rightHalfBubblePlacesCameraInwardLeftOfCancelWithZeroOverlap() {
        val bubbleX = 1080 - 36 - bubbleSizePx
        val cancel = BubbleCancelLayout.computePlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = 1400,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        val camera = BubbleCancelLayout.computeCameraPlacement(
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            cancelPlacement = cancel,
            cancelSizePx = cancelSizePx,
            cameraSizePx = cancelSizePx,
            gapPx = cameraGapPx,
        )

        assertEquals(BubblePopoverAnchorSide.LEFT, camera.side)
        assertEquals(cancel.x - cameraGapPx - cancelSizePx, camera.x)
        assertEquals(cancel.y, camera.y)
        assertTrue(camera.x + cancelSizePx <= cancel.x)
        assertTrue(camera.x >= 24)
    }

    @Test
    fun narrowSafeAreaStacksCameraVerticallyWithinInsetsWithZeroOverlap() {
        // Right-clamped cancel leaves no room further right -> stacks cleanly above cancel
        val cancelRight = BubbleCancelPlacement(
            x = 244,
            y = 500,
            side = BubblePopoverAnchorSide.RIGHT,
        )
        val cameraAbove = BubbleCancelLayout.computeCameraPlacement(
            safeLeftPx = 24,
            safeTopPx = 80,
            safeRightPx = 376,
            safeBottomPx = 920,
            cancelPlacement = cancelRight,
            cancelSizePx = cancelSizePx,
            cameraSizePx = cancelSizePx,
            gapPx = cameraGapPx,
        )
        assertEquals(cancelRight.x, cameraAbove.x)
        assertEquals(cancelRight.y - cameraGapPx - cancelSizePx, cameraAbove.y)
        assertTrue(cameraAbove.y >= 80)
        assertTrue(cameraAbove.y + cancelSizePx <= cancelRight.y)

        // When also at the top safe inset, stacks cleanly below cancel
        val cancelTopLeft = BubbleCancelPlacement(
            x = 24,
            y = 80,
            side = BubblePopoverAnchorSide.LEFT,
        )
        val cameraBelow = BubbleCancelLayout.computeCameraPlacement(
            safeLeftPx = 24,
            safeTopPx = 80,
            safeRightPx = 376,
            safeBottomPx = 920,
            cancelPlacement = cancelTopLeft,
            cancelSizePx = cancelSizePx,
            cameraSizePx = cancelSizePx,
            gapPx = cameraGapPx,
        )
        assertEquals(cancelTopLeft.x, cameraBelow.x)
        assertEquals(cancelTopLeft.y + cancelSizePx + cameraGapPx, cameraBelow.y)
        assertTrue(cameraBelow.y >= cancelTopLeft.y + cancelSizePx)
        assertTrue(cameraBelow.y + cancelSizePx <= 920)
    }

    @Test
    fun quickPickStripPlacesAboveBubbleAndFlipsBelowWhenNearTopWithoutClipping() {
        val bubbleX = 1080 - 36 - bubbleSizePx // right edge: 870
        val stripW = 360
        val stripH = 300

        // Standard right-edge bubble: strip right-aligns to bubble and sits cleanly above it
        val above = BubbleQuickPickLayout.computePlacement(
            screenWidthPx = 1080,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = 1400,
            bubbleSizePx = bubbleSizePx,
            stripWidthPx = stripW,
            stripHeightPx = stripH,
            gapPx = gapPx,
        )
        assertTrue(above.alignRight)
        assertEquals(bubbleX + bubbleSizePx - stripW, above.x)
        assertEquals(1400 - gapPx - stripH, above.y)
        assertTrue(above.y + stripH <= 1400)

        // Bubble near top safe inset: flips cleanly below bubble without overlapping
        val below = BubbleQuickPickLayout.computePlacement(
            screenWidthPx = 1080,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = 36,
            bubbleY = 120,
            bubbleSizePx = bubbleSizePx,
            stripWidthPx = stripW,
            stripHeightPx = stripH,
            gapPx = gapPx,
        )
        assertFalse(below.alignRight)
        assertEquals(36, below.x)
        assertEquals(120 + bubbleSizePx + gapPx, below.y)
        assertTrue(below.y >= 120 + bubbleSizePx)
        assertTrue(below.y + stripH <= 2260)
    }

    @Test
    fun belowPlacementCentersHorizontallyDirectlyBelowBubble() {
        val bubbleX = 1080 - 36 - bubbleSizePx // 870
        val bubbleY = 1200
        val placement = BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = bubbleY,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )

        assertEquals(bubbleX + (bubbleSizePx - cancelSizePx) / 2, placement.x)
        assertEquals(bubbleY + bubbleSizePx + gapPx, placement.y)
        assertEquals(BubblePopoverAnchorSide.LEFT, placement.side)
        assertTrue(placement.y + cancelSizePx <= 2260)
    }

    @Test
    fun belowPlacementClampsHorizontallyAtLeftAndRightSafeInsets() {
        val leftClamped = BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 60,
            safeTopPx = 100,
            safeRightPx = 1020,
            safeBottomPx = 2260,
            bubbleX = 12,
            bubbleY = 1000,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(60, leftClamped.x)
        assertEquals(1000 + bubbleSizePx + gapPx, leftClamped.y)

        val rightClamped = BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 60,
            safeTopPx = 100,
            safeRightPx = 1020,
            safeBottomPx = 2260,
            bubbleX = 910,
            bubbleY = 1000,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(1020 - cancelSizePx, rightClamped.x)
        assertEquals(1000 + bubbleSizePx + gapPx, rightClamped.y)
    }

    @Test
    fun belowPlacementFlipsCleanlyAboveBubbleWhenNearBottomEdge() {
        val bubbleX = 36
        val bubbleY = 2020 // belowY = 2020 + 174 + 30 = 2224; 2224 + 132 = 2356 > 2260
        val flipped = BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = bubbleY,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )

        assertEquals(bubbleX + (bubbleSizePx - cancelSizePx) / 2, flipped.x)
        assertEquals(bubbleY - cancelSizePx - gapPx, flipped.y)
        assertTrue(flipped.y >= 100)
        assertTrue(flipped.y + cancelSizePx <= bubbleY)

        // Exact boundary fit still stays below
        val exactFitY = 2260 - cancelSizePx - gapPx - bubbleSizePx
        val staysBelow = BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = 1080,
            screenHeightPx = 2400,
            safeLeftPx = 24,
            safeTopPx = 100,
            safeRightPx = 1056,
            safeBottomPx = 2260,
            bubbleX = bubbleX,
            bubbleY = exactFitY,
            bubbleSizePx = bubbleSizePx,
            cancelSizePx = cancelSizePx,
            gapPx = gapPx,
        )
        assertEquals(2260 - cancelSizePx, staysBelow.y)
    }
}
