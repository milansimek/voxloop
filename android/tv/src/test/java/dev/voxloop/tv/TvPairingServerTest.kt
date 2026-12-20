package dev.voxloop.tv

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TvPairingServerTest {

    @Test
    fun servesFormWhenGetPinMatchesAndRejectsWrongPin() {
        val ok = TvPairingServer.handleRequest(
            method = "GET",
            target = "/?pin=482910",
            body = "",
            expectedPin = "482910",
            currentServerUrl = "https://example.org:8452",
            currentDeviceName = "Living Room TV",
            onPaired = {},
        )
        assertEquals(200, ok.statusCode)
        assertTrue(ok.body.contains("""name="pin" value="482910""""))
        assertTrue(ok.body.contains("Living Room TV"))
        assertTrue(ok.body.contains("https://example.org:8452"))

        val forbidden = TvPairingServer.handleRequest(
            method = "GET",
            target = "/?pin=000000",
            body = "",
            expectedPin = "482910",
            currentServerUrl = "",
            currentDeviceName = "Fire TV",
            onPaired = {},
        )
        assertEquals(403, forbidden.statusCode)
    }

    @Test
    fun acceptsValidPairSubmissionAndInvokesCallback() {
        var paired: PairingPayload? = null
        val body = "pin=482910&server_url=https%3A%2F%2Fmy-server.example%3A8452%2F&token=sec%2Bret&device_name=Bedroom+Box"

        val resp = TvPairingServer.handleRequest(
            method = "POST",
            target = "/pair",
            body = body,
            expectedPin = "482910",
            currentServerUrl = "",
            currentDeviceName = "Android TV",
            onPaired = { paired = it },
        )

        assertEquals(200, resp.statusCode)
        assertTrue(resp.body.contains("Connected!"))
        assertNotNull(paired)
        assertEquals("https://my-server.example:8452", paired!!.serverUrl)
        assertEquals("sec+ret", paired!!.token)
        assertEquals("Bedroom Box", paired!!.deviceName)
    }

    @Test
    fun rejectsWrongPinAndInvalidServerUrlOnPair() {
        var called = false
        val wrongPin = TvPairingServer.handleRequest(
            method = "POST",
            target = "/pair",
            body = "pin=999999&server_url=https%3A%2F%2Fexample.org&device_name=TV",
            expectedPin = "482910",
            currentServerUrl = "",
            currentDeviceName = "TV",
            onPaired = { called = true },
        )
        assertEquals(403, wrongPin.statusCode)
        assertFalse(called)

        val badScheme = TvPairingServer.handleRequest(
            method = "POST",
            target = "/pair",
            body = "pin=482910&server_url=javascript%3Aalert(1)&device_name=TV",
            expectedPin = "482910",
            currentServerUrl = "",
            currentDeviceName = "TV",
            onPaired = { called = true },
        )
        assertEquals(400, badScheme.statusCode)
        assertFalse(called)
    }

    @Test
    fun parsesFormAndFallbackDeviceNames() {
        val parsed = TvPairingServer.parseFormBody("a=hello+world&b=https%3A%2F%2Ftest.local%3A8452")
        assertEquals("hello world", parsed["a"])
        assertEquals("https://test.local:8452", parsed["b"])
        assertNull(parsed["missing"])

        assertEquals("Fire TV", TvPrefs.fallbackDeviceName("Amazon", "AFTMM"))
        assertEquals("Fire TV", TvPrefs.fallbackDeviceName("Other", "AFTSS"))
        assertEquals("MIBOX4", TvPrefs.fallbackDeviceName("Xiaomi", "MIBOX4"))
        assertEquals("Android TV", TvPrefs.fallbackDeviceName("", ""))
    }
}
