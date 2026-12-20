package si.goat.mobile.features.mcpapp

import android.content.Context
import android.os.Looper
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.features.richcontent.livehtml.LocalThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS
import si.goat.mobile.features.richcontent.livehtml.MobileWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.WidgetWebViewSlotRegistration
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.mcpapp.McpAppBodyPhase
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineHeightCache
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineSlotState
import si.goat.mobile.features.devtools.mcpapp.McpAppStateMachine
import si.goat.mobile.features.devtools.mcpapp.ResourcesMcpAppStrings
import si.goat.mobile.features.devtools.mcpapp.ThreadMcpAppInline
import si.goat.mobile.features.devtools.mcpapp.computeMcpAppInlineSlotState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h900dp")
class McpAppPoolAndLifecycleTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Before
    fun setUp() {
        mobileWidgetWebViewLru.reset()
        McpAppInlineHeightCache.clear()
    }

    @After
    fun tearDown() {
        mobileWidgetWebViewLru.reset()
        McpAppInlineHeightCache.clear()
    }

    @Test
    fun inlineRegistersWithSharedLruPoolEvictsReleasesWebViewAndRestoresOnTap() {
        val host = RecordingMcpAppHost()
        val navigator = makeMcpAppTestNavigator()
        val slotKey = McpAppInlineHeightCache.slotKey("env-1", "t-source", "item-1")
        val composeHost = McpAppTestComposeHost()
        try {
            composeHost.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalThreadWidgetVisibility provides MobileWidgetVisibility(visible = true, sizeVisible = 2f),
                    ) {
                        Box(Modifier.width(360.dp)) {
                            ThreadMcpAppInline(
                                environmentId = "env-1",
                                threadId = "t-source",
                                conversationThreadId = "t-source",
                                itemId = "item-1",
                                revision = "rev-1",
                                host = host,
                            )
                        }
                    }
                }
            }

            composeHost.pumpFrames()
            assertTrue("Inline slot must register as active in shared LRU pool", mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals(1, host.openCalls.size)
            assertEquals(
                "Expected open session, closeTraces=${host.openCalls[0].session.closeTraces}",
                0,
                host.openCalls[0].session.closeCount,
            )
            assertEquals(1, composeHost.findWebViews().size)

            // Evict by registering 2 newer visible slots in the same visibility bucket in the shared LRU pool.
            mobileWidgetWebViewLru.updateSlot(
                "other-visual-1",
                WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 2f),
            )
            mobileWidgetWebViewLru.updateSlot(
                "other-visual-2",
                WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 2f),
            )

            val evictedNodes = composeHost.collectSemanticsNodes()
            assertFalse("Evicted inline slot must be inactive in pool", mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals("Evicted inline session must be closed", 1, host.openCalls[0].session.closeCount)
            assertEquals("Evicted inline WebView must be released", 0, composeHost.findWebViews().size)

            val texts = evictedNodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .map { it.text }
            assertTrue("Expected server label in restore placeholder, got $texts", texts.contains("Linear"))
            assertTrue(
                "Expected RN restore hint in placeholder, got $texts",
                texts.contains("Tap or scroll to restore app"),
            )

            val restoreNode = evictedNodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription)
                    .orEmpty()
                    .contains("Restore Linear app")
            }
            assertNotNull("Expected Restore Linear app button semantics", restoreNode)
            assertEquals(Role.Button, restoreNode!!.config.getOrNull(SemanticsProperties.Role))

            // Tapping the restore placeholder touches the slot, recreates the session and remounts the WebView.
            val clickAction = restoreNode.config.getOrNull(SemanticsActions.OnClick)
            assertNotNull("Restore placeholder must be clickable", clickAction)
            clickAction!!.action!!.invoke()

            composeHost.pumpFrames()
            assertTrue("Restored slot must be active again in shared LRU pool", mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals("Restoring must open a new MCP app session", 2, host.openCalls.size)
            assertEquals(0, host.openCalls[1].session.closeCount)
            assertEquals(1, composeHost.findWebViews().size)
        } finally {
            composeHost.dispose()
        }
    }

    @Test
    fun inlineReleasesWebViewAndSessionWhenScrolledAwayAndRestoresWhenVisible() {
        val host = RecordingMcpAppHost()
        val navigator = makeMcpAppTestNavigator()
        val slotKey = McpAppInlineHeightCache.slotKey("env-1", "t-source", "item-scroll")
        var visibility by mutableStateOf(MobileWidgetVisibility(visible = true, sizeVisible = 220f))

        val composeHost = McpAppTestComposeHost()
        try {
            composeHost.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalThreadWidgetVisibility provides visibility,
                    ) {
                        Box(Modifier.width(360.dp)) {
                            ThreadMcpAppInline(
                                environmentId = "env-1",
                                threadId = "t-source",
                                conversationThreadId = "t-source",
                                itemId = "item-scroll",
                                revision = null,
                                host = host,
                            )
                        }
                    }
                }
            }

            composeHost.pumpFrames()
            assertTrue(mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals(1, host.openCalls.size)
            assertEquals(1, composeHost.findWebViews().size)

            // Scroll offscreen per RN's visibility rule.
            visibility = MobileWidgetVisibility(visible = false, sizeVisible = 0f)
            val offscreenNodes = composeHost.collectSemanticsNodes()
            assertFalse(mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals(1, host.openCalls[0].session.closeCount)
            assertEquals(0, composeHost.findWebViews().size)
            val offscreenTexts = offscreenNodes
                .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }
                .map { it.text }
            assertTrue(offscreenTexts.contains("Tap or scroll to restore app"))

            // Scroll back into view and settle past the 120ms hydration debounce.
            visibility = MobileWidgetVisibility(visible = true, sizeVisible = 220f)
            composeHost.pumpFrames()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS + 40L))
            composeHost.pumpFrames()

            assertTrue(mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals(2, host.openCalls.size)
            assertEquals(0, host.openCalls[1].session.closeCount)
            assertEquals(1, composeHost.findWebViews().size)
        } finally {
            composeHost.dispose()
        }
    }

    @Test
    fun inlineReleasesWebViewAndSessionWhenActivityIsBackgrounded() {
        val host = RecordingMcpAppHost()
        val navigator = makeMcpAppTestNavigator()
        val slotKey = McpAppInlineHeightCache.slotKey("env-1", "t-source", "item-bg")
        val composeHost = McpAppTestComposeHost()
        try {
            composeHost.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalThreadWidgetVisibility provides MobileWidgetVisibility(visible = true, sizeVisible = 2f),
                    ) {
                        Box(Modifier.width(360.dp)) {
                            ThreadMcpAppInline(
                                environmentId = "env-1",
                                threadId = "t-source",
                                conversationThreadId = "t-source",
                                itemId = "item-bg",
                                revision = null,
                                host = host,
                            )
                        }
                    }
                }
            }

            composeHost.pumpFrames()
            assertTrue(mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals(1, host.openCalls.size)
            assertEquals(
                "Expected open session, closeTraces=${host.openCalls[0].session.closeTraces}",
                0,
                host.openCalls[0].session.closeCount,
            )

            // Background the activity (ON_STOP) without pumping Compose frames (matching Android's paused frame clock).
            composeHost.controller.pause().stop()
            shadowOf(Looper.getMainLooper()).idle()

            assertFalse("Backgrounded activity must evict inline slot", mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals("Backgrounded activity must close active session", 1, host.openCalls[0].session.closeCount)

            // Return to foreground (ON_START / ON_RESUME) and wait for hydration.
            composeHost.controller.start().resume()
            composeHost.pumpFrames()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS + 40L))
            composeHost.pumpFrames()

            assertTrue("Returning to foreground must restore slot", mobileWidgetWebViewLru.isActive(slotKey))
            assertEquals("Returning to foreground must recreate session", 2, host.openCalls.size)
            assertEquals(0, host.openCalls[1].session.closeCount)
            assertEquals(1, composeHost.findWebViews().size)
        } finally {
            composeHost.dispose()
        }
    }

    @Test
    fun inlineSlotStateHelperMirrorsRnVisibilityLifecycleAndTeardownRules() {
        val doc = McpAppDocument(
            server = "Linear",
            frameUrl = "https://127.0.0.1:43123/api/assets/tok/app.html",
            allow = "",
        )
        val active = McpAppStateMachine.onResolved(doc) as McpAppBodyPhase.Active
        val loaded = McpAppStateMachine.onPageLoaded(active) as McpAppBodyPhase.Active
        assertTrue(loaded.loaded)
        val deactivated = McpAppStateMachine.onDeactivated(loaded) as McpAppBodyPhase.Active
        assertFalse(deactivated.loaded)

        val visible = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = false,
            routeFocused = true,
            activityForeground = true,
            feedVisibility = MobileWidgetVisibility(visible = true, sizeVisible = 240f),
        )
        assertEquals(McpAppInlineSlotState(enabled = true, visible = true, sizeVisible = 240f), visible)

        val standalone = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = false,
            routeFocused = true,
            activityForeground = true,
            feedVisibility = null,
        )
        assertEquals(McpAppInlineSlotState(enabled = true, visible = true, sizeVisible = null), standalone)

        val scrolledAway = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = false,
            routeFocused = true,
            activityForeground = true,
            feedVisibility = MobileWidgetVisibility(visible = false, sizeVisible = 0f),
        )
        assertEquals(McpAppInlineSlotState(enabled = true, visible = false, sizeVisible = 0f), scrolledAway)

        val backgrounded = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = false,
            routeFocused = true,
            activityForeground = false,
            feedVisibility = MobileWidgetVisibility(visible = true, sizeVisible = 240f),
        )
        assertEquals(McpAppInlineSlotState(enabled = true, visible = false, sizeVisible = 0f), backgrounded)

        val unfocused = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = false,
            routeFocused = false,
            activityForeground = true,
            feedVisibility = MobileWidgetVisibility(visible = true, sizeVisible = 240f),
        )
        assertEquals(McpAppInlineSlotState(enabled = true, visible = false, sizeVisible = 0f), unfocused)

        for (nonSlotPhase in listOf(
            McpAppBodyPhase.Resolving,
            McpAppBodyPhase.Unavailable,
            McpAppBodyPhase.Closed("Linear"),
            McpAppBodyPhase.NavigatedAway("Linear"),
            McpAppBodyPhase.Failed("Linear"),
        )) {
            val state = computeMcpAppInlineSlotState(
                phase = nonSlotPhase,
                presentedFullscreen = false,
                routeFocused = true,
                activityForeground = true,
                feedVisibility = MobileWidgetVisibility(visible = true, sizeVisible = 240f),
            )
            assertFalse("Expected LRU disabled for $nonSlotPhase", state.enabled)
            assertFalse(state.visible)
            assertNull(state.sizeVisible)
        }
        val inFullscreen = computeMcpAppInlineSlotState(
            phase = active,
            presentedFullscreen = true,
            routeFocused = true,
            activityForeground = true,
            feedVisibility = MobileWidgetVisibility(visible = true, sizeVisible = 240f),
        )
        assertFalse(inFullscreen.enabled)
        assertFalse(inFullscreen.visible)

        val strings = ResourcesMcpAppStrings(ApplicationProvider.getApplicationContext<Context>().resources)
        assertEquals("Restore Linear app", strings.restoreA11y("Linear"))
        assertEquals("Tap or scroll to restore app", strings.restoreHint())
    }
}
