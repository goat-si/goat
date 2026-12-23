package ai.trygoat.bridge.pairing

import ai.trygoat.bridge.ReversingBox
import ai.trygoat.bridge.preferences
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class PairingTest {
    private val token = "Az09_-".repeat(6)

    private fun code(endpoint: String, more: String = "", version: String = "1") =
        "goat2-bridge://pair?v=$version&endpoint=" + java.net.URLEncoder.encode(endpoint, "UTF-8") + "&token=$token$more"

    @Test
    fun onlySafeAddressesAreAccepted() {
        assertNotNull(PairingLink.parse(code("wss://host.example:8443/android-bridge/v1"), false))
        assertNotNull(PairingLink.parse(code("ws://127.0.0.1:9000/android-bridge/v1"), true))
        val refused = listOf(
            code("ws://127.0.0.1:9000/android-bridge/v1"),
            code("ws://host.example/android-bridge/v1"),
            code("http://host.example/"),
            code("wss://user:pw@host.example/"),
            code("wss://host.example/#x"),
            code("wss://host.example:99999/"),
            code("wss://host.example/", version = "2"),
            code("wss://host.example/", more = "&token=$token"),
            "goat2-bridge://pair?v=1&endpoint=wss%3A%2F%2Fhost.example&token=short",
            "https://example.com",
        )
        for (text in refused) assertNull(text, PairingLink.parse(text, false))
        for (name in listOf("localhost", "127.0.0.1.example.com", "10.0.0.5")) {
            assertNull(name, PairingLink.parse(code("ws://$name/"), true))
        }
    }

    @Test
    fun theStoredTokenIsSealedAndCanBeWiped() {
        val stored = preferences("pairing")
        val store = PairingStore(stored, ReversingBox(), false)
        val id = store.deviceId
        store.save(PairingLink("wss://host.example/android-bridge/v1", token))
        assertFalse(stored.all.values.any { it.toString().contains(token) })
        assertEquals(token, store.load()?.token)
        store.isRefused = true
        store.save(PairingLink("wss://host.example/android-bridge/v1", token))
        assertFalse(store.isRefused)
        store.wipe()
        assertNull(store.load())
        assertFalse(store.isPaired)
        assertEquals(id, store.deviceId)
    }

    @Test
    fun aLinkNeverPrintsItsToken() {
        val link = PairingLink.parse(code("wss://host.example:8443/android-bridge/v1"), false)!!
        assertEquals("host.example:8443", link.displayAddress)
        assertFalse(link.toString().contains(token))
        assertTrue(BridgeProof.newNonce().length == 43)
    }
}

