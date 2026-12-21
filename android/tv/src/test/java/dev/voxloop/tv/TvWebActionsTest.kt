package dev.voxloop.tv

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TvWebActionsTest {

    @Test
    fun allowsOnlyHttpAndHttpsUrls() {
        assertTrue(TvWebActions.isAllowedUrl("https://example.org/docs"))
        assertTrue(TvWebActions.isAllowedUrl("http://192.168.1.50:8452/page"))
        assertTrue(TvWebActions.isAllowedUrl("HTTPS://EXAMPLE.COM"))

        assertFalse(TvWebActions.isAllowedUrl("javascript:alert(1)"))
        assertFalse(TvWebActions.isAllowedUrl("file:///etc/passwd"))
        assertFalse(TvWebActions.isAllowedUrl("content://settings/system"))
        assertFalse(TvWebActions.isAllowedUrl("data:text/html,<h1>x</h1>"))
        assertFalse(TvWebActions.isAllowedUrl("intent://scan/#Intent;end"))
        assertFalse(TvWebActions.isAllowedUrl("about:blank"))
        assertFalse(TvWebActions.isAllowedUrl("https://example.org/has space"))
        assertFalse(TvWebActions.isAllowedUrl(""))
    }

    @Test
    fun clampsZoomAndComputesNextZoom() {
        assertEquals(50, TvWebActions.clampZoom(10))
        assertEquals(300, TvWebActions.clampZoom(999))
        assertEquals(125, TvWebActions.clampZoom(125))

        assertEquals(115, TvWebActions.nextZoom(100, "zoom_in"))
        assertEquals(85, TvWebActions.nextZoom(100, "zoom_out"))
        assertEquals(100, TvWebActions.nextZoom(160, "zoom_reset"))
        assertEquals(220, TvWebActions.nextZoom(100, "zoom_set", 220))
        assertEquals(300, TvWebActions.nextZoom(295, "zoom_in"))
        assertEquals(50, TvWebActions.nextZoom(55, "zoom_out"))

        val js = TvWebActions.buildZoomJs(400)
        assertTrue(js.contains("style.zoom='300%'"))
    }

    @Test
    fun buildsContainerAwareRafMomentumScrollAndScrollByJs() {
        val scrollDown = TvWebActions.buildScrollJs("scroll_down", 0.75)
        assertTrue(scrollDown.contains("overflowY"))
        assertTrue(scrollDown.contains("window.__vlScrollTarget"))
        assertTrue(scrollDown.contains("window.__vlScroller"))
        assertTrue(scrollDown.contains("requestAnimationFrame"))
        assertTrue(scrollDown.contains("behavior: 'instant'"))
        assertTrue(scrollDown.contains("Math.exp(-dt / 42)"))
        assertTrue(scrollDown.contains("0.750"))
        assertFalse(scrollDown.contains("behavior: 'smooth'"))
        assertFalse(scrollDown.contains("behavior: 'auto'"))

        val scrollTop = TvWebActions.buildScrollJs("scroll_top")
        assertTrue(scrollTop.contains("cancelAnimationFrame"))
        assertTrue(scrollTop.contains("sc.remX = 0"))
        assertTrue(scrollTop.contains("sc.remY = 0"))
        assertTrue(scrollTop.contains("scrollTo({ top: 0, behavior: 'instant' })"))
        assertFalse(scrollTop.contains("behavior: 'smooth'"))
        assertFalse(scrollTop.contains("behavior: 'auto'"))

        val scrollBottom = TvWebActions.buildScrollJs("scroll_bottom")
        assertTrue(scrollBottom.contains("scrollTo({ top: target.scrollHeight, behavior: 'instant' })"))
        assertFalse(scrollBottom.contains("behavior: 'smooth'"))
        assertFalse(scrollBottom.contains("behavior: 'auto'"))

        val scrollBy = TvWebActions.buildScrollByJs(0.1, -0.25)
        assertTrue(scrollBy.contains("window.__vlScroller"))
        assertTrue(scrollBy.contains("requestAnimationFrame"))
        assertTrue(scrollBy.contains("behavior: 'instant'"))
        assertTrue(scrollBy.contains("0.1000"))
        assertTrue(scrollBy.contains("-0.2500"))
        assertFalse(scrollBy.contains("behavior: 'smooth'"))
        assertFalse(scrollBy.contains("behavior: 'auto'"))
    }

    @Test
    fun clampsVirtualPointerWithinUnitSquare() {
        val moved = TvWebActions.movePointer(0.5f, 0.5f, 0.2, -0.3)
        assertEquals(0.7f, moved.x, 0.0001f)
        assertEquals(0.2f, moved.y, 0.0001f)

        val clampedHigh = TvWebActions.movePointer(0.9f, 0.9f, 5.0, 5.0)
        assertEquals(1.0f, clampedHigh.x, 0.0001f)
        assertEquals(1.0f, clampedHigh.y, 0.0001f)

        val clampedLow = TvWebActions.movePointer(0.1f, 0.1f, -5.0, -5.0)
        assertEquals(0.0f, clampedLow.x, 0.0001f)
        assertEquals(0.0f, clampedLow.y, 0.0001f)

        val nanSafe = TvWebActions.movePointer(0.4f, 0.6f, Double.NaN, null)
        assertEquals(0.4f, nanSafe.x, 0.0001f)
        assertEquals(0.6f, nanSafe.y, 0.0001f)
    }

    @Test
    fun safelyEscapesClickAndInputTextJs() {
        val clickJs = TvWebActions.buildClickJs("button[data-id=\"ok\"]", "Sign 'In'\nNow</script>")
        assertTrue(clickJs.contains("""button[data-id=\"ok\"]"""))
        assertTrue(clickJs.contains("""Sign \'In\'\nNow\u003C/script\u003E"""))
        assertFalse(clickJs.contains("</script>"))

        val inputJs = TvWebActions.buildInputTextJs("Hello \"world\"\nline2</script>", submit = true)
        assertTrue(inputJs.contains("""Hello \"world\"\nline2\u003C/script\u003E"""))
        assertTrue(inputJs.contains("var shouldSubmit = true;"))
        assertTrue(inputJs.contains("new Event('input'"))
        assertTrue(inputJs.contains("new KeyboardEvent('keydown'"))
        assertFalse(inputJs.contains("</script>"))
    }
}
