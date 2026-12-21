package dev.voxloop.tv

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class TvRuntimeBusTest {

    @Before
    fun setUp() {
        TvRuntimeBus.resetForTests()
    }

    @After
    fun tearDown() {
        TvRuntimeBus.resetForTests()
    }

    @Test
    fun buffersOpenUrlWhileBackgroundedAndConsumesOnResume() {
        TvRuntimeBus.setActivityForeground(false)

        val first = TvEvent.OpenUrl(
            id = "e1",
            url = "https://example.org/first",
            targetDevice = "tv-1",
            label = "First",
            fromPeer = "assistant",
            createdAt = "2026-12-21T00:00:00Z",
        )
        val second = TvEvent.OpenUrl(
            id = "e2",
            url = "https://example.org/second",
            targetDevice = "tv-1",
            label = "Second",
            fromPeer = "assistant",
            createdAt = "2026-12-21T00:00:05Z",
        )

        assertTrue(TvRuntimeBus.dispatchIncomingEvent(first))
        assertTrue(TvRuntimeBus.dispatchIncomingEvent(second))

        TvRuntimeBus.setActivityForeground(true)
        val consumed = TvRuntimeBus.consumePendingOpenUrl()
        assertNotNull(consumed)
        assertEquals("https://example.org/second", consumed!!.url)
        assertEquals("Second", consumed.label)
        assertNull(TvRuntimeBus.consumePendingOpenUrl())
    }

    @Test
    fun buffersHomeWakeAndIgnoresNonWakeBrowserActionsWhileBackgrounded() {
        TvRuntimeBus.setActivityForeground(false)

        val scrollAction = TvEvent.BrowserAction(
            id = "b1",
            action = "scroll_down",
            targetDevice = "tv-1",
            amount = 0.5,
            zoomPercent = null,
            selector = "",
            text = "",
            dx = null,
            dy = null,
            submit = false,
            fromPeer = "phone",
            createdAt = "",
        )
        assertFalse(TvRuntimeBus.dispatchIncomingEvent(scrollAction))
        assertNull(TvRuntimeBus.consumePendingOpenUrl())
        assertFalse(TvRuntimeBus.consumePendingHome())

        val openUrl = TvEvent.OpenUrl(
            id = "e3",
            url = "https://example.org/doc",
            targetDevice = "tv-1",
            label = "Doc",
            fromPeer = "assistant",
            createdAt = "",
        )
        assertTrue(TvRuntimeBus.dispatchIncomingEvent(openUrl))

        val homeAction = TvEvent.BrowserAction(
            id = "b2",
            action = "home",
            targetDevice = "tv-1",
            amount = null,
            zoomPercent = null,
            selector = "",
            text = "",
            dx = null,
            dy = null,
            submit = false,
            fromPeer = "phone",
            createdAt = "",
        )
        assertTrue(TvRuntimeBus.dispatchIncomingEvent(homeAction))
        assertNull(TvRuntimeBus.consumePendingOpenUrl())
        assertTrue(TvRuntimeBus.consumePendingHome())
        assertFalse(TvRuntimeBus.consumePendingHome())
    }

    @Test
    fun deliversEventsLiveWhenForegroundedWithoutStoringPending() = runBlocking {
        val received = mutableListOf<TvEvent>()
        val collectJob = launch(Dispatchers.Unconfined) {
            TvRuntimeBus.events.collect { received.add(it) }
        }
        try {
            TvRuntimeBus.setActivityForeground(true)

            val openEvent = TvEvent.OpenUrl(
                id = "e4",
                url = "https://example.org/live",
                targetDevice = "tv-1",
                label = "Live",
                fromPeer = "assistant",
                createdAt = "",
            )
            val moveEvent = TvEvent.BrowserAction(
                id = "b3",
                action = "pointer_move",
                targetDevice = "tv-1",
                amount = null,
                zoomPercent = null,
                selector = "",
                text = "",
                dx = 0.05,
                dy = -0.02,
                submit = false,
                fromPeer = "phone",
                createdAt = "",
            )

            assertFalse(TvRuntimeBus.dispatchIncomingEvent(openEvent))
            assertFalse(TvRuntimeBus.dispatchIncomingEvent(moveEvent))

            assertNull(TvRuntimeBus.consumePendingOpenUrl())
            assertFalse(TvRuntimeBus.consumePendingHome())
            assertEquals(listOf(openEvent, moveEvent), received)
        } finally {
            collectJob.cancel()
        }
    }

    @Test
    fun updatesConnectionStatusAndInterpolatesPointerSmoothly() {
        TvRuntimeBus.updateConnectionStatus(ConnectionState.CONNECTED, "Connected")
        assertEquals(ConnectionState.CONNECTED, TvRuntimeBus.connectionStatus.value.state)
        assertEquals("Connected", TvRuntimeBus.connectionStatus.value.detail)

        val firstStep = TvPointerOverlayView.interpolateStep(0.0f, 0.0f, 1.0f, 0.0f)
        assertFalse(firstStep.arrived)
        assertEquals(0.42f, firstStep.x, 0.0001f)
        assertEquals(0.0f, firstStep.y, 0.0001f)

        val snapped = TvPointerOverlayView.interpolateStep(0.9996f, 0.5f, 1.0f, 0.5f)
        assertTrue(snapped.arrived)
        assertEquals(1.0f, snapped.x, 0.0001f)
        assertEquals(0.5f, snapped.y, 0.0001f)
    }
}
