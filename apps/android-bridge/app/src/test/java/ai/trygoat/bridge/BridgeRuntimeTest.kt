package ai.trygoat.bridge

import android.content.ComponentName
import android.content.Context
import android.provider.Settings
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.access.AgentPresenceOverlay
import ai.trygoat.bridge.access.DeviceControlAccessibilityService
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.diag.AccessibilityDisconnect
import ai.trygoat.bridge.net.BridgeTransport
import ai.trygoat.bridge.net.LinkEnd
import ai.trygoat.bridge.net.LinkState
import ai.trygoat.bridge.notify.NotificationBridgeService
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
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.util.concurrent.CopyOnWriteArrayList

/** The wiring of the real runtime with a transport in memory. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class)
class BridgeRuntimeTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val scope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher())
    private val sent = CopyOnWriteArrayList<JSONObject>()
    private var closed = 0
    private var asked = 0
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

    /** Each of these ends a transfer. Without that, the next computer or the next session could finish it. */
    @Test
    fun aTransferEndsWithEverythingThatEndsTheWorkOfTheComputer() {
        val staged = context.noBackupFilesDir.resolve("incoming/incoming")
        val begin = """{"id":"p1","op":"file_put","params":{"transferId":"00000000000000000000000000000000","offset":0,"name":"n","size":3,""" +
            """"sha256":"0000000000000000000000000000000000000000000000000000000000000000","dataBase64":"AQ=="}}"""
        val endings = mapOf<String, () -> Unit>(
            "pause" to { runtime.control.pause(Origin.PERSON) },
            "revoke" to { runtime.control.revoke(Origin.PERSON) },
            "another computer" to { runtime.pair(target) },
            "a lost connection" to { listener!!.onEnd(LinkEnd.LOST) },
        )
        for ((name, end) in endings) {
            connect()
            runtime.control.resume(Origin.PERSON)
            listener!!.onText(begin)
            // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
            for (attempt in 1..500) if (!staged.exists()) Thread.sleep(10)
            assertTrue(name + ": " + sent.lastOrNull(), staged.exists())
            end()
            assertFalse(name, staged.exists())
        }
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
    fun sharedFilesEndWithTheirPairing() {
        connect()
        runtime.inbox.add("for the first computer", "a".byteInputStream())
        assertTrue(runtime.pair(PairingLink("ws://127.0.0.1:9001/android-bridge/v1", "u".repeat(40))))
        assertTrue("another computer", runtime.inbox.list().isEmpty())
        for (origin in Origin.entries) {
            runtime.inbox.add("before the revoke", "a".byteInputStream())
            runtime.control.revoke(origin)
            assertTrue("revoked by $origin", runtime.inbox.list().isEmpty())
            assertTrue(runtime.pair(target))
        }
    }

    @Test
    fun theChoicesOfThePersonSurviveARestart() {
        assertFalse("off until the person wants it", runtime.pausesWithVolumeKey || runtime.isScreenCovered)
        runtime.pausesWithVolumeKey = true
        runtime.isScreenCovered = true
        val restarted = BridgeRuntime(context, ReversingBox(), transport, scope)
        assertTrue(restarted.pausesWithVolumeKey && restarted.isScreenCovered)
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

    private fun health(): JSONObject {
        val id = "why${asked++}"
        listener!!.onText("""{"id":"$id","op":"health"}""")
        // The screen is read on a thread of its own.
        val giveUp = System.nanoTime() + 10_000_000_000
        while (System.nanoTime() < giveUp) {
            sent.lastOrNull { it.optString("id") == id }?.let { return it.getJSONObject("result") }
            Thread.sleep(5) // discipline-allow: test-fixed-sleep the pause between two looks, bounded by giveUp
        }
        throw AssertionError("health was not answered")
    }

    @Test
    fun theReasonForAMissingServiceFollowsTheSwitchAndTheWayItLeft() {
        connect()
        assertEquals("turned_off", health().getString("accessibilityDisconnectReason"))
        assertEquals("notification_access_off", health().getString("notificationDisconnectReason"))

        val own = ComponentName(context, DeviceControlAccessibilityService::class.java)
        val other = "com.example/.Reader"
        fun switchOn(value: String) = Settings.Secure.putString(context.contentResolver, "enabled_accessibility_services", value)
        switchOn(other)
        assertEquals("turned_off", health().getString("accessibilityDisconnectReason"))
        switchOn(other + ":" + own.flattenToString())
        assertEquals("not_connected_yet", health().getString("accessibilityDisconnectReason"))

        val port = FakeDevice(emptyList())
        val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).get()
        runtime.attachDevice(port, AgentPresenceOverlay(service, runtime.control, scope) { SCREEN })
        assertFalse(health().has("accessibilityDisconnectReason"))
        runtime.detachDevice(port, AccessibilityDisconnect.UNBOUND)
        val told = sent.last { it.optString("event") == "service_state" }.getJSONObject("payload")
        assertFalse(told.getBoolean("accessibilityEnabled"))
        assertEquals("service_unbound", told.getString("accessibilityDisconnectReason"))
        runtime.detachDevice(port, AccessibilityDisconnect.DESTROYED)
        assertEquals("the first reason stays", "service_unbound", health().getString("accessibilityDisconnectReason"))
        switchOn(other)
        assertEquals("turned_off", health().getString("accessibilityDisconnectReason"))

        val listeners = own.packageName + "/" + NotificationBridgeService::class.java.name
        Settings.Secure.putString(context.contentResolver, "enabled_notification_listeners", listeners)
        assertEquals("notification_listener_unbound", health().getString("notificationDisconnectReason"))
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

