package ai.trygoat.bridge

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.net.BridgeTransport
import ai.trygoat.bridge.net.LinkState
import ai.trygoat.bridge.pairing.PairingLink
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The wiring of the real runtime with a transport in memory. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class)
class BridgeRuntimeTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val scope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher())
    private val sent = ArrayList<JSONObject>()
    private var closed = 0
    private var listener: BridgeTransport.Listener? = null
    private val transport = object : BridgeTransport {
        override fun open(pairing: PairingLink, deviceId: String, listener: BridgeTransport.Listener): BridgeTransport.Link {
            this@BridgeRuntimeTest.listener = listener
            return object : BridgeTransport.Link {
                override fun send(text: String) = sent.add(JSONObject(text))

                override fun close() {
                    closed++
                }
            }.also(listener::onOpen)
        }
    }
    private val runtime = BridgeRuntime(context, ReversingBox(), transport, scope)
    private val target = PairingLink("ws://127.0.0.1:9000/android-bridge/v1", "t".repeat(40))

    @After
    fun stop() = scope.cancel()

    private fun connect() {
        assertTrue(runtime.pair(target))
        runtime.connect()
        assertEquals(LinkState.CONNECTED, runtime.link.state.value)
    }

    private fun events() = sent.filter { it.has("event") }.map { it.getString("event") }

    @Test
    fun revokeOnThePhoneTellsTheHostWipesThePairingAndHangsUp() {
        connect()
        runtime.control.revoke(Origin.PERSON)
        assertEquals("revoked", events().last())
        assertNull(runtime.pairing.load())
        assertFalse(runtime.isReadyToConnect)
        assertEquals(LinkState.OFF, runtime.link.state.value)
        assertTrue(closed > 0)
    }

    @Test
    fun revokeFromTheHostIsAnsweredFirst() {
        connect()
        listener!!.onText("""{"id":"r1","op":"control_state","params":{"action":"revoke_all"}}""")
        val order = sent.map { it.optString("id").ifEmpty { it.getString("event") } }
        assertEquals(listOf("r1", "revoked"), order.takeLast(2))
        assertNull(runtime.pairing.load())
        assertEquals(LinkState.OFF, runtime.link.state.value)
    }

    @Test
    fun aPauseSurvivesARestartAndANewPairing() {
        connect()
        runtime.control.pause(Origin.PERSON)
        assertEquals("person", sent.last().getJSONObject("payload").getString("by"))
        runtime.control.revoke(Origin.PERSON)
        val restarted = BridgeRuntime(context, ReversingBox(), transport, scope)
        assertTrue(restarted.control.snapshot().revoked)
        assertTrue(restarted.pair(target))
        assertEquals(PausedBy.PERSON, restarted.control.snapshot().pausedBy)
        assertFalse(restarted.control.snapshot().revoked)
    }

    @Test
    fun contentOfOtherAppsStaysOnThePhoneWhilePaused() {
        connect()
        runtime.emitContent("notification_posted", JSONObject())
        runtime.control.pause(Origin.PERSON)
        runtime.emitContent("notification_posted", JSONObject())
        assertEquals(1, events().count { it == "notification_posted" })
        runtime.control.resume(Origin.PERSON)
        assertEquals("service_state", events().last())
    }

    @Test
    fun thePersonCanProtectAndAllowApps() {
        assertFalse(runtime.guard.isBlocked("com.example.notes"))
        runtime.setAppAllowed("com.example.notes", false)
        assertTrue(runtime.guard.isBlocked("com.example.notes"))
        runtime.setAppAllowed("com.example.notes", true)
        assertFalse(runtime.guard.isBlocked("com.example.notes"))
        runtime.setAppAllowed("com.android.settings", true)
        assertFalse(runtime.guard.isBlocked("com.android.settings"))
        runtime.setAppAllowed("com.android.settings", false)
        assertTrue(runtime.guard.isBlocked("com.android.settings"))
    }

    @Test
    fun healthWorksWithoutTheAccessibilityService() {
        connect()
        listener!!.onText("""{"id":"h","op":"health"}""")
        val result = sent.last { it.optString("id") == "h" }.getJSONObject("result")
        assertEquals("goat2-android-bridge/v1", result.getString("protocol"))
        assertFalse(result.getBoolean("accessibilityEnabled"))
        assertTrue(result.getBoolean("penConnected"))
    }
}

