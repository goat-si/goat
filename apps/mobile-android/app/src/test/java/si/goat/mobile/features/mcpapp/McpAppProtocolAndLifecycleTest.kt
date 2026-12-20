package si.goat.mobile.features.mcpapp

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_DEFAULT_HEIGHT_DP
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_INLINE_MAX_HEIGHT_DP
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_MAX_HEIGHT_DP
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_MIN_HEIGHT_DP
import si.goat.mobile.features.devtools.mcpapp.McpAppDisplayMode
import si.goat.mobile.features.devtools.mcpapp.McpAppFullscreenExitCoordinator
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineHeightCache
import si.goat.mobile.features.devtools.mcpapp.McpAppInlinePresentationController
import si.goat.mobile.features.devtools.mcpapp.McpAppProtocolHandler
import si.goat.mobile.features.devtools.mcpapp.ResourcesMcpAppStrings
import si.goat.mobile.features.devtools.mcpapp.clampMcpAppHeight
import si.goat.mobile.features.devtools.mcpapp.mcpAppInlineHeight
import si.goat.mobile.features.devtools.mcpapp.mcpAppOpenFullscreenText
import si.goat.mobile.features.devtools.mcpapp.resolveMcpAppForFullscreen

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpAppProtocolAndLifecycleTest {
    /**
     * These tests write Compose state outside a composition. Once an earlier Compose test started Compose's
     * global snapshot observer, each write posts a message to the main looper for Compose's main dispatcher.
     * Run it here: if Robolectric's reset dropped it, that dispatcher would stay marked as scheduled and no
     * later Compose class in this sandbox would get frames.
     */
    @After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private class FakeMcpAppHost(
        private val forkParentMap: Map<String, String> = emptyMap(),
    ) : GoatRichContentHost {
        data class ResolveCall(
            val environmentId: String,
            val threadId: String,
            val itemId: String,
            val revision: String?,
        )

        val resolveCalls = mutableListOf<ResolveCall>()
        val conversationRequests = mutableListOf<Triple<String, String, String?>>()
        val awaitingFlows = mutableMapOf<Pair<String, String>, MutableStateFlow<Boolean>>()
        var documentToReturn: McpAppDocument = McpAppDocument(
            server = "Linear",
            frameUrl = "https://127.0.0.1:43123/api/assets/tok/app.html",
            allow = "clipboard-write",
        )

        fun awaitingFlow(environmentId: String, threadId: String): MutableStateFlow<Boolean> =
            awaitingFlows.getOrPut(environmentId to threadId) { MutableStateFlow(false) }

        override fun conversationThreadFor(
            environmentId: String,
            threadId: String,
            requested: String?,
        ): String {
            conversationRequests += Triple(environmentId, threadId, requested)
            if (requested == null) return threadId
            var current: String? = requested
            repeat(64) {
                if (current == threadId) return requested
                current = forkParentMap[current]
            }
            return threadId
        }

        override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> =
            awaitingFlow(environmentId, threadId).asStateFlow()

        override suspend fun resolveMcpApp(
            environmentId: String,
            threadId: String,
            itemId: String,
            revision: String?,
        ): HostCallResult<McpAppDocument> {
            resolveCalls += ResolveCall(environmentId, threadId, itemId, revision)
            return HostCallResult.Success(documentToReturn)
        }
    }

    private fun navigator(vararg missing: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        GoatRouteName.entries.filter { it !in missing }.forEach { registry.register(it) { } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = { })
    }

    @Test
    fun fullscreenResolveUsesHostConversationThreadForAndPassesRevision() = runTest {
        val host = FakeMcpAppHost(forkParentMap = mapOf("t-fork" to "t-source"))
        val route = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-5",
            conversationThreadId = "t-fork",
            revision = "rev-9",
        )

        val resolved = resolveMcpAppForFullscreen(host, route)

        assertEquals("t-fork", resolved.conversationThreadId)
        assertEquals(listOf(Triple("env-1", "t-source", "t-fork")), host.conversationRequests)
        assertEquals(
            listOf(FakeMcpAppHost.ResolveCall("env-1", "t-source", "item-5", "rev-9")),
            host.resolveCalls,
        )
        assertTrue(resolved.result is HostCallResult.Success)
    }

    @Test
    fun fullscreenResolveFallsBackToSourceThreadWhenRequestedIsNotDescendant() = runTest {
        val host = FakeMcpAppHost(forkParentMap = mapOf("t-fork" to "t-other"))
        val route = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-5",
            conversationThreadId = "t-fork",
            revision = "rev-2",
        )

        val resolved = resolveMcpAppForFullscreen(host, route)

        assertEquals("t-source", resolved.conversationThreadId)
        assertEquals("rev-2", host.resolveCalls.single().revision)
    }

    @Test
    fun fullscreenAutoExitsWhenConversationThreadAwaitsUserWhileOnTop() = runTest {
        val host = FakeMcpAppHost(forkParentMap = mapOf("t-fork" to "t-source"))
        val topRouteFlow = MutableStateFlow(true)
        var backCalls = 0
        val coordinator = McpAppFullscreenExitCoordinator(
            isTopRoute = { topRouteFlow.value },
            onGoBack = { backCalls += 1 },
        )

        val job = launch {
            coordinator.observeAutoExit(host, "env-1", "t-fork", topRouteFlow)
        }
        advanceUntilIdle()
        assertEquals(0, backCalls)

        // Ancestor thread awaiting user must NOT exit when conversationThreadId is the fork.
        host.awaitingFlow("env-1", "t-source").value = true
        advanceUntilIdle()
        assertEquals(0, backCalls)

        // Conversation thread awaiting user while on top MUST exit once.
        host.awaitingFlow("env-1", "t-fork").value = true
        advanceUntilIdle()
        assertEquals(1, backCalls)
        assertTrue(coordinator.didExit)

        // Subsequent flips never double-exit.
        host.awaitingFlow("env-1", "t-fork").value = false
        advanceUntilIdle()
        host.awaitingFlow("env-1", "t-fork").value = true
        advanceUntilIdle()
        assertEquals(1, backCalls)

        job.cancel()
    }

    @Test
    fun fullscreenDoesNotAutoExitWhileCoveredAndExitsWhenFocusReturnsIfStillAwaiting() = runTest {
        val host = FakeMcpAppHost()
        val topRouteFlow = MutableStateFlow(false)
        var backCalls = 0
        val coordinator = McpAppFullscreenExitCoordinator(
            isTopRoute = { topRouteFlow.value },
            onGoBack = { backCalls += 1 },
        )

        val job = launch {
            coordinator.observeAutoExit(host, "env-1", "t-conv", topRouteFlow)
        }
        advanceUntilIdle()

        // Covered screen must not pop the screen above it.
        host.awaitingFlow("env-1", "t-conv").value = true
        advanceUntilIdle()
        assertEquals(0, backCalls)

        // If awaiting clears before focus returns, returning to top stays open.
        host.awaitingFlow("env-1", "t-conv").value = false
        advanceUntilIdle()
        topRouteFlow.value = true
        advanceUntilIdle()
        assertEquals(0, backCalls)

        // Cover again, become awaiting, then uncover while still awaiting -> auto-exits.
        topRouteFlow.value = false
        advanceUntilIdle()
        host.awaitingFlow("env-1", "t-conv").value = true
        advanceUntilIdle()
        assertEquals(0, backCalls)

        topRouteFlow.value = true
        advanceUntilIdle()
        assertEquals(1, backCalls)

        job.cancel()
    }

    @Test
    fun inlineHeightClampsMatchRnConstantsAndBounds() {
        assertEquals(80, MCP_APP_MIN_HEIGHT_DP)
        assertEquals(320, MCP_APP_DEFAULT_HEIGHT_DP)
        assertEquals(2000, MCP_APP_MAX_HEIGHT_DP)
        assertEquals(420, MCP_APP_INLINE_MAX_HEIGHT_DP)

        assertEquals(320, clampMcpAppHeight(Double.NaN))
        assertEquals(320, clampMcpAppHeight(Double.POSITIVE_INFINITY))
        assertEquals(80, clampMcpAppHeight(0.0))
        assertEquals(80, clampMcpAppHeight(79.4))
        assertEquals(241, clampMcpAppHeight(240.5))
        assertEquals(2000, clampMcpAppHeight(5000.0))

        assertNull(mcpAppInlineHeight(null))
        assertNull(mcpAppInlineHeight(Double.NaN))
        assertNull(mcpAppInlineHeight(Double.NEGATIVE_INFINITY))
        assertEquals(80, mcpAppInlineHeight(12.0))
        assertEquals(260, mcpAppInlineHeight(259.6))
        assertEquals(420, mcpAppInlineHeight(420.0))
        assertEquals(420, mcpAppInlineHeight(1200.0))
    }

    @Test
    fun inlineProtocolRefusesFullscreenWhileAwaitingUserOrInactiveOrUnfocused() = runTest {
        val host = FakeMcpAppHost()
        val posted = mutableListOf<String>()
        val forwarded = mutableListOf<String>()
        var enterAttempts = 0
        var focused = true

        val handler = McpAppProtocolHandler(
            displayMode = McpAppDisplayMode.INLINE,
            postToApp = { posted += it },
            isAwaitingUser = { host.awaitingFlow("env-1", "t-fork").value },
            isFocused = { focused },
            onEnterFullscreen = {
                enterAttempts += 1
                true
            },
            forwardToSession = { json, _ -> forwarded += json },
        )

        val request = """{"jsonrpc":"2.0","id":11,"method":"ui/request-display-mode","params":{"mode":"fullscreen"}}"""

        // 1. Refused when awaitingUser is true even if userActivated and focused.
        host.awaitingFlow("env-1", "t-fork").value = true
        handler.handleFrameMessage(request, userActivated = true)
        assertEquals(0, enterAttempts)
        assertTrue(forwarded.isEmpty())
        assertEquals("inline", JSONObject(posted.last()).getJSONObject("result").getString("mode"))
        assertEquals(11, JSONObject(posted.last()).getInt("id"))

        // 2. Refused when userActivated is false.
        host.awaitingFlow("env-1", "t-fork").value = false
        handler.handleFrameMessage(request, userActivated = false)
        assertEquals(0, enterAttempts)
        assertEquals("inline", JSONObject(posted.last()).getJSONObject("result").getString("mode"))

        // 3. Refused when screen is not focused.
        focused = false
        handler.handleFrameMessage(request, userActivated = true)
        assertEquals(0, enterAttempts)
        assertEquals("inline", JSONObject(posted.last()).getJSONObject("result").getString("mode"))

        // 4. Allowed when userActivated, not awaitingUser, and focused.
        focused = true
        handler.handleFrameMessage(request, userActivated = true)
        assertEquals(1, enterAttempts)
        assertTrue(forwarded.isEmpty())
    }

    @Test
    fun inlineRequestDisplayModeNavigatesWithAllFiveParamsAndReturnsInlineOnClose() {
        val nav = navigator()
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-fork"))))
        val hostKey = nav.stack.last().key
        var sessionClosedBeforeNavigate = false

        val controller = McpAppInlinePresentationController(
            environmentId = "env-1",
            threadId = "t-source",
            conversationThreadId = "t-fork",
            itemId = "item-42",
            revisionProvider = { "rev-7" },
            navigator = nav,
            hostEntryKey = hostKey,
        )
        assertTrue(controller.isHostFocused)
        assertFalse(controller.presentedFullscreen)

        val entered = controller.tryEnterFullscreen(
            awaitingUser = false,
            userActivated = true,
            onBeforeNavigate = { sessionClosedBeforeNavigate = true },
        )
        assertTrue(entered)
        assertTrue(sessionClosedBeforeNavigate)
        assertTrue(controller.presentedFullscreen)
        assertFalse(controller.isHostFocused)
        assertEquals(
            GoatRoute.ThreadMcpApp(
                ref = GoatThreadRef("env-1", "t-source"),
                itemId = "item-42",
                conversationThreadId = "t-fork",
                revision = "rev-7",
            ),
            nav.topRoute,
        )
        assertFalse(controller.checkReturnedFromFullscreen())

        // Closing fullscreen pops ThreadMcpApp and returns focus to the thread screen.
        assertTrue(nav.goBack())
        assertTrue(controller.isHostFocused)
        assertTrue(controller.checkReturnedFromFullscreen())
        assertFalse(controller.presentedFullscreen)
    }

    @Test
    fun inlineProtocolHandlesSizeChangedTeardownCapabilitiesAndPassthrough() {
        val posted = mutableListOf<String>()
        val forwarded = mutableListOf<Pair<String, Boolean>>()
        val heights = mutableListOf<Int>()
        var teardownCount = 0
        var enterAttempts = 0

        val handler = McpAppProtocolHandler(
            displayMode = McpAppDisplayMode.INLINE,
            postToApp = { posted += it },
            isAwaitingUser = { false },
            isFocused = { true },
            onInlineHeightChanged = { heights += it },
            onEnterFullscreen = {
                enterAttempts += 1
                true
            },
            onRequestTeardown = { teardownCount += 1 },
            forwardToSession = { json, active -> forwarded += json to active },
        )

        // ui/initialize declares only inline -> fullscreen request must be refused while ui/initialize forwards.
        val initMsg = """{"jsonrpc":"2.0","id":1,"method":"ui/initialize","params":{"appCapabilities":{"availableDisplayModes":["inline"]}}}"""
        handler.handleFrameMessage(initMsg, userActivated = false)
        assertEquals(1, forwarded.size)

        val fsReq = """{"jsonrpc":"2.0","id":"req-2","method":"ui/request-display-mode","params":{"mode":"fullscreen"}}"""
        handler.handleFrameMessage(fsReq, userActivated = true)
        assertEquals(0, enterAttempts)
        assertEquals("inline", JSONObject(posted.last()).getJSONObject("result").getString("mode"))
        assertEquals("req-2", JSONObject(posted.last()).getString("id"))

        // size-changed clamps to [80, 420] and still forwards notification.
        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","method":"ui/notifications/size-changed","params":{"height":50}}""",
            userActivated = false,
        )
        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","method":"ui/notifications/size-changed","params":{"height":999}}""",
            userActivated = false,
        )
        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","method":"ui/notifications/size-changed","params":{"height":275.4}}""",
            userActivated = false,
        )
        assertEquals(listOf(80, 420, 275), heights)

        // request-teardown triggers teardown callback.
        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","method":"ui/notifications/request-teardown","params":{}}""",
            userActivated = true,
        )
        assertEquals(1, teardownCount)

        // Normal tools/call forwards untouched with userActivated flag.
        val toolCall = """{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fetch","arguments":{}}}"""
        handler.handleFrameMessage(toolCall, userActivated = true)
        assertEquals(toolCall to true, forwarded.last())
    }

    @Test
    fun fullscreenProtocolExitsOnInlineDisplayModeAndTeardown() {
        val posted = mutableListOf<String>()
        var exitCalls = 0
        var teardownCalls = 0

        val handler = McpAppProtocolHandler(
            displayMode = McpAppDisplayMode.FULLSCREEN,
            postToApp = { posted += it },
            isAwaitingUser = { false },
            isFocused = { true },
            onExitFullscreen = { exitCalls += 1 },
            onRequestTeardown = { teardownCalls += 1 },
            forwardToSession = { _, _ -> },
        )

        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","id":9,"method":"ui/request-display-mode","params":{"mode":"inline"}}""",
            userActivated = true,
        )
        assertEquals(1, exitCalls)
        assertEquals("inline", JSONObject(posted.last()).getJSONObject("result").getString("mode"))

        handler.handleFrameMessage(
            """{"jsonrpc":"2.0","method":"ui/notifications/request-teardown","params":{}}""",
            userActivated = false,
        )
        assertEquals(1, teardownCalls)
    }

    @Test
    fun fullscreenDeferredExitWaitsForTopRouteAndDoesNotDoublePopWithAwaitingUser() = runTest {
        val host = FakeMcpAppHost()
        val topRouteFlow = MutableStateFlow(false)
        var backCalls = 0
        val coordinator = McpAppFullscreenExitCoordinator(
            isTopRoute = { topRouteFlow.value },
            onGoBack = { backCalls += 1 },
        )

        val job = launch {
            coordinator.observeAutoExit(host, "env-1", "t-conv", topRouteFlow)
        }
        advanceUntilIdle()

        coordinator.requestExit()
        assertTrue(coordinator.exitPending)
        assertFalse(coordinator.didExit)
        assertEquals(0, backCalls)

        host.awaitingFlow("env-1", "t-conv").value = true
        advanceUntilIdle()
        assertEquals(0, backCalls)

        topRouteFlow.value = true
        advanceUntilIdle()
        assertEquals(1, backCalls)
        assertTrue(coordinator.didExit)

        job.cancel()
    }

    @Test
    fun inlinePresentationControllerRefusesUnregisteredOrUnfocusedOrAwaiting() {
        val navUnregistered = navigator(GoatRouteName.ThreadMcpApp)
        val unregisteredController = McpAppInlinePresentationController(
            environmentId = "env-1",
            threadId = "t-source",
            conversationThreadId = "t-fork",
            itemId = "item-1",
            revisionProvider = { "rev-1" },
            navigator = navUnregistered,
            hostEntryKey = null,
        )
        assertFalse(unregisteredController.tryEnterFullscreen(awaitingUser = false, userActivated = true))
        assertFalse(unregisteredController.presentedFullscreen)
        assertTrue(navUnregistered.stack.isEmpty())

        val nav = navigator()
        nav.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-fork"))))
        val hostKey = nav.stack.last().key
        val controller = McpAppInlinePresentationController(
            environmentId = "env-1",
            threadId = "t-source",
            conversationThreadId = "t-fork",
            itemId = "item-1",
            revisionProvider = { "rev-1" },
            navigator = nav,
            hostEntryKey = hostKey,
        )
        assertFalse(controller.tryEnterFullscreen(awaitingUser = true, userActivated = true))
        assertFalse(controller.tryEnterFullscreen(awaitingUser = false, userActivated = false))

        // Pushing a sheet over the thread blurs the inline host.
        nav.navigate(GoatRoute.ThreadSettingsSheet(GoatThreadRef("env-1", "t-fork")))
        assertFalse(controller.isHostFocused)
        assertFalse(controller.tryEnterFullscreen(awaitingUser = false, userActivated = true))
        assertFalse(controller.presentedFullscreen)
    }

    @Test
    fun inlineHeightCacheAndOpenFullscreenCopyMatchRn() {
        McpAppInlineHeightCache.clear()
        val key = McpAppInlineHeightCache.slotKey("env-1", "t-source", "item-1")
        assertNull(McpAppInlineHeightCache.get(key))
        McpAppInlineHeightCache.put(key, 260)
        assertEquals(260, McpAppInlineHeightCache.get(key))
        McpAppInlineHeightCache.clear()

        val strings = ResourcesMcpAppStrings(ApplicationProvider.getApplicationContext<Context>().resources)
        assertEquals("The Linear app is open full screen", mcpAppOpenFullscreenText("Linear", strings))
    }
}
