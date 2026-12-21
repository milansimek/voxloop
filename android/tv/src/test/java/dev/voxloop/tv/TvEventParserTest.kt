package dev.voxloop.tv

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TvEventParserTest {

    @Test
    fun parsesOpenUrlEvent() {
        val json = """
            {
              "id": "evt-1",
              "url": "https://example.org/dashboard",
              "target_device": "tv-a1b2c3d4",
              "label": "Main Dashboard",
              "from_peer": "assistant",
              "created_at": "2026-12-20T22:00:00Z"
            }
        """.trimIndent()

        val event = TvEventParser.parseEvent("open_url", json) as? TvEvent.OpenUrl
        assertNotNull(event)
        assertEquals("evt-1", event!!.id)
        assertEquals("https://example.org/dashboard", event.url)
        assertEquals("tv-a1b2c3d4", event.targetDevice)
        assertEquals("Main Dashboard", event.label)
        assertEquals("assistant", event.fromPeer)
        assertEquals("2026-12-20T22:00:00Z", event.createdAt)
    }

    @Test
    fun parsesOpenUrlWithNullOptionalFields() {
        val json = """{"url":"https://example.org","label":null,"target_device":null}"""
        val event = TvEventParser.parseEvent("open_url", json) as? TvEvent.OpenUrl
        assertNotNull(event)
        assertEquals("https://example.org", event!!.url)
        assertEquals("", event.label)
        assertEquals("", event.targetDevice)
    }

    @Test
    fun parsesStandardBrowserActions() {
        val scroll = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"a1","action":"scroll_down","target_device":"tv","amount":0.8}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(scroll)
        assertEquals("scroll_down", scroll!!.action)
        assertEquals(0.8, scroll.amount!!, 0.0001)

        val zoom = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"a2","action":"zoom_set","zoom_percent":140}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(zoom)
        assertEquals("zoom_set", zoom!!.action)
        assertEquals(140, zoom.zoomPercent)

        val click = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"a3","action":"click","selector":"#submit","text":"Approve"}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(click)
        assertEquals("click", click!!.action)
        assertEquals("#submit", click.selector)
        assertEquals("Approve", click.text)
    }

    @Test
    fun parsesTouchpadAndKeyboardBrowserActions() {
        val move = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"p1","action":"pointer_move","dx":0.12,"dy":-0.08}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(move)
        assertEquals("pointer_move", move!!.action)
        assertEquals(0.12, move.dx!!, 0.0001)
        assertEquals(-0.08, move.dy!!, 0.0001)

        val click = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"p2","action":"pointer_click"}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(click)
        assertEquals("pointer_click", click!!.action)

        val scrollBy = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"p3","action":"scroll_by","dx":-0.05,"dy":0.25}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(scrollBy)
        assertEquals("scroll_by", scrollBy!!.action)
        assertEquals(-0.05, scrollBy.dx!!, 0.0001)
        assertEquals(0.25, scrollBy.dy!!, 0.0001)

        val inputSubmit = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"p4","action":"input_text","text":"quarterly metrics","submit":true}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(inputSubmit)
        assertEquals("input_text", inputSubmit!!.action)
        assertEquals("quarterly metrics", inputSubmit.text)
        assertTrue(inputSubmit.submit)

        val inputNoSubmit = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"p5","action":"input_text","text":"draft"}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(inputNoSubmit)
        assertEquals("draft", inputNoSubmit!!.text)
        assertFalse(inputNoSubmit.submit)
    }

    @Test
    fun matchesTargetDeviceRules() {
        assertTrue(TvEventParser.matchesTargetDevice("", "tv-12345678"))
        assertTrue(TvEventParser.matchesTargetDevice("   ", "tv-12345678"))
        assertTrue(TvEventParser.matchesTargetDevice("tv", "tv-12345678"))
        assertTrue(TvEventParser.matchesTargetDevice("TV", "tv-12345678"))
        assertTrue(TvEventParser.matchesTargetDevice("tv-12345678", "tv-12345678"))
        assertTrue(TvEventParser.matchesTargetDevice("TV-12345678", "tv-12345678"))
        assertFalse(TvEventParser.matchesTargetDevice("tv-deadbeef", "tv-12345678"))
        assertFalse(TvEventParser.matchesTargetDevice("phone-1", "tv-12345678"))
    }

    @Test
    fun parsesDisplayModeActionWithPicturePayload() {
        val full = TvEventParser.parseEvent(
            "browser_action",
            """
                {
                  "id": "d1",
                  "action": "display_mode",
                  "text": "custom",
                  "picture": {
                    "contrast": 0.92,
                    "brightness": -8,
                    "saturation": 1.15,
                    "warmth": 12,
                    "black_level": 16,
                    "white_level": 235
                  }
                }
            """.trimIndent(),
        ) as? TvEvent.BrowserAction
        assertNotNull(full)
        assertEquals("display_mode", full!!.action)
        assertEquals("custom", full.text)
        assertNotNull(full.picture)
        assertEquals(0.92f, full.picture!!.contrast, 0.0001f)
        assertEquals(-8f, full.picture!!.brightness, 0.0001f)
        assertEquals(1.15f, full.picture!!.saturation, 0.0001f)
        assertEquals(12f, full.picture!!.warmth, 0.0001f)
        assertEquals(16f, full.picture!!.blackLevel, 0.0001f)
        assertEquals(235f, full.picture!!.whiteLevel, 0.0001f)

        val presetWithoutPicture = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"d2","action":"display_mode","text":"tv_range"}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(presetWithoutPicture)
        assertEquals("tv_range", presetWithoutPicture!!.text)
        assertNull(presetWithoutPicture.picture)

        val invalidPicture = TvEventParser.parseEvent(
            "browser_action",
            """{"id":"d3","action":"display_mode","text":"custom","picture":{}}"""
        ) as? TvEvent.BrowserAction
        assertNotNull(invalidPicture)
        assertNull(invalidPicture!!.picture)
    }

    @Test
    fun rejectsMalformedOrUnknownEvents() {
        assertNull(TvEventParser.parseEvent("open_url", "not json"))
        assertNull(TvEventParser.parseEvent("open_url", """{"url":""}"""))
        assertNull(TvEventParser.parseEvent("browser_action", """{"action":""}"""))
        assertNull(TvEventParser.parseEvent("heartbeat", """{"ok":true}"""))
        assertNull(TvEventParser.parseEvent("browser_action", ""))
    }
}
