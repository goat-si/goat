package si.goat.mobile.features.mcpapp

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.features.devtools.mcpapp.McpAppBodyPhase
import si.goat.mobile.features.devtools.mcpapp.McpAppConfirmController
import si.goat.mobile.features.devtools.mcpapp.McpAppRelayEvent
import si.goat.mobile.features.devtools.mcpapp.McpAppStateMachine
import si.goat.mobile.features.devtools.mcpapp.parseMcpAppRelayMessage

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpAppRelayAndStateTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private val secret = "secret-token-42"

    @Test
    fun relayParserAcceptsValidSecretWithActiveFlag() {
        val raw = """{"secret":"$secret","active":true,"message":{"jsonrpc":"2.0","id":7,"method":"ui/initialize"}}"""
        val event = parseMcpAppRelayMessage(raw, secret)
        assertTrue(event is McpAppRelayEvent.FrameMessage)
        val frame = event as McpAppRelayEvent.FrameMessage
        assertTrue(frame.userActivated)
        // org.json escapes "/" as "\/"; compare the parsed message, which is what the page's JSON.parse sees.
        val message = org.json.JSONObject(frame.messageJson)
        assertEquals("ui/initialize", message.getString("method"))
        assertEquals(7, message.getInt("id"))
    }

    @Test
    fun relayParserTreatsMissingOrNonBooleanActiveAsFalse() {
        val stringActive = """{"secret":"$secret","active":"true","message":{"jsonrpc":"2.0","method":"ping"}}"""
        val parsedString = parseMcpAppRelayMessage(stringActive, secret) as McpAppRelayEvent.FrameMessage
        assertFalse(parsedString.userActivated)

        val omittedActive = """{"secret":"$secret","message":{"jsonrpc":"2.0","method":"ping"}}"""
        val parsedOmitted = parseMcpAppRelayMessage(omittedActive, secret) as McpAppRelayEvent.FrameMessage
        assertFalse(parsedOmitted.userActivated)
    }

    @Test
    fun relayParserRecognizesNavigatedAwaySignal() {
        val raw = """{"secret":"$secret","active":false,"message":{"goat2":"navigated"}}"""
        assertEquals(McpAppRelayEvent.NavigatedAway, parseMcpAppRelayMessage(raw, secret))
    }

    @Test
    fun relayParserDropsWrongMissingOrMalformedPayloads() {
        val invalidPayloads = listOf(
            null,
            "",
            "not-json",
            "[]",
            "\"plain\"",
            """{"secret":"wrong","active":true,"message":{"jsonrpc":"2.0"}}""",
            """{"active":true,"message":{"jsonrpc":"2.0"}}""",
            """{"secret":42,"active":true,"message":{"jsonrpc":"2.0"}}""",
            """{"secret":"wrong","message":{"goat2":"navigated"}}""",
            """{"secret":"$secret","active":true}""",
            """{"secret":"$secret","active":true,"message":null}""",
            """{"secret":"$secret","active":true,"message":{"jsonrpc":"2.0"}} trailing""",
        )

        for (payload in invalidPayloads) {
            assertNull("Expected drop for payload=$payload", parseMcpAppRelayMessage(payload, secret))
        }
        assertNull(parseMcpAppRelayMessage("""{"secret":"","message":{"jsonrpc":"2.0"}}""", ""))
    }

    @Test
    fun stateMachineHandlesCrashRestartOnceThenFails() {
        val doc = McpAppDocument(
            server = "Figma",
            frameUrl = "https://127.0.0.1:43123/api/assets/tok/app.html",
            allow = "clipboard-write",
        )
        val state0 = McpAppStateMachine.onResolved(doc)
        assertTrue(state0 is McpAppBodyPhase.Active)
        assertEquals(0, (state0 as McpAppBodyPhase.Active).generation)
        assertFalse(state0.loaded)

        val loaded = McpAppStateMachine.onPageLoaded(state0) as McpAppBodyPhase.Active
        assertTrue(loaded.loaded)

        // First render process crash restarts once (generation 0 -> 1) and resets loaded.
        val restarted = McpAppStateMachine.onRenderProcessGone(loaded)
        assertTrue(restarted is McpAppBodyPhase.Active)
        restarted as McpAppBodyPhase.Active
        assertEquals(1, restarted.generation)
        assertFalse(restarted.loaded)

        // Second render process crash transitions to Failed ("Unable to load the Figma app").
        val crashed = McpAppStateMachine.onRenderProcessGone(restarted)
        assertEquals(McpAppBodyPhase.Failed("Figma"), crashed)
    }

    @Test
    fun stateMachineHandlesNavigatedAwayClosedAndRestore() {
        val doc = McpAppDocument(
            server = "Linear",
            frameUrl = "https://127.0.0.1:43123/api/assets/tok/app.html",
            allow = "",
        )
        val active = McpAppStateMachine.onResolved(doc) as McpAppBodyPhase.Active

        assertEquals(
            McpAppBodyPhase.NavigatedAway("Linear"),
            McpAppStateMachine.onNavigatedAway(active),
        )

        val closed = McpAppStateMachine.onClosed(active)
        assertEquals(McpAppBodyPhase.Closed("Linear"), closed)

        val restored = McpAppStateMachine.onRestore(doc, previousDocumentKey = active.documentKey)
        assertEquals(active.documentKey + 1, restored.documentKey)
        assertEquals(0, restored.generation)
        assertFalse(restored.loaded)

        assertEquals(McpAppBodyPhase.Failed("Linear"), McpAppStateMachine.onLoadError(active))
        assertEquals(McpAppBodyPhase.Unavailable, McpAppStateMachine.onResolveFailed())

        val badUrlDoc = McpAppDocument(server = "   ", frameUrl = "javascript:alert(1)", allow = "")
        assertEquals(McpAppBodyPhase.Failed(null), McpAppStateMachine.onResolved(badUrlDoc))
        assertEquals("App", McpAppStateMachine.serverLabel("  ", "App"))
    }

    @Test
    fun confirmControllerResolvesApproveDeclineSupersededAndDismissAll() = runTest {
        val controller = McpAppConfirmController(cancelLabel = "Cancel")

        val first = async {
            controller.confirm("Open a link from Demo?", "https://example.com", "Open")
        }
        advanceUntilIdle()
        assertEquals("Open a link from Demo?", controller.pending.value?.title)
        assertEquals("Open", controller.pending.value?.action)
        assertEquals("Cancel", controller.pending.value?.cancelLabel)

        controller.respond(true)
        assertTrue(first.await())
        assertNull(controller.pending.value)

        // Superseded confirm immediately declines the earlier request (Android alert replacement rule).
        val earlier = async {
            controller.confirm("Send this message from Demo?", "Hi", "Send")
        }
        advanceUntilIdle()
        val later = async {
            controller.confirm("Save a file from Demo?", "a.txt", "Save")
        }
        advanceUntilIdle()
        assertFalse(earlier.await())
        assertEquals("Save a file from Demo?", controller.pending.value?.title)

        // Screen exit / teardown declines any still-pending confirm.
        controller.dismissAll()
        assertFalse(later.await())
        assertNull(controller.pending.value)
    }
}
