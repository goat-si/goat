package si.goat.mobile.features.mcpapp

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composer
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.util.Locale
import java.util.TimeZone
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.media.McpAppHostDisplayMode
import si.goat.mobile.features.richcontent.livehtml.LocalThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.MobileWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_INLINE_MAX_HEIGHT_DP
import si.goat.mobile.features.devtools.mcpapp.McpAppFullscreenScreen
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineHeightCache
import si.goat.mobile.features.devtools.mcpapp.ThreadMcpAppInline
import si.goat.mobile.features.devtools.mcpapp.mcpAppStyleVariables
import si.goat.mobile.features.devtools.mcpapp.mcpAppUserAgent

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w480dp-h900dp")
class McpAppHostContextAndCallbacksTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private lateinit var originalLocale: Locale
    private lateinit var originalTimeZone: TimeZone

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        originalTimeZone = TimeZone.getDefault()
        mobileWidgetWebViewLru.reset()
        McpAppInlineHeightCache.clear()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        TimeZone.setDefault(originalTimeZone)
        mobileWidgetWebViewLru.reset()
        McpAppInlineHeightCache.clear()
    }

    @Test
    fun inlineOpensSessionWithValidatedConversationThreadAndFreshHostContext() {
        Locale.setDefault(Locale.US)
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"))

        val host = RecordingMcpAppHost(forkParentMap = mapOf("t-fork" to "t-source"))
        val navigator = makeMcpAppTestNavigator()
        var darkTheme by mutableStateOf(false)
        var widthDp by mutableStateOf(360)

        val composeHost = McpAppTestComposeHost()
        try {
            composeHost.setContent {
                GoatNativeTheme(darkTheme = darkTheme) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalThreadWidgetVisibility provides MobileWidgetVisibility(visible = true, sizeVisible = 200f),
                    ) {
                        Box(Modifier.fillMaxSize()) {
                            Box(Modifier.width(widthDp.dp)) {
                                ThreadMcpAppInline(
                                    environmentId = "env-1",
                                    threadId = "t-source",
                                    conversationThreadId = "t-fork",
                                    itemId = "item-ctx-inline",
                                    revision = "rev-4",
                                    host = host,
                                )
                            }
                        }
                    }
                }
            }

            composeHost.pumpFrames()
            assertEquals(1, host.openCalls.size)
            val open = host.openCalls.single()
            assertEquals("env-1", open.environmentId)
            assertEquals("t-source", open.threadId)
            assertEquals("t-fork", open.conversationThreadId)
            assertEquals("item-ctx-inline", open.itemId)
            assertTrue(host.conversationRequests.any { it == Triple("env-1", "t-source", "t-fork") })

            val lightContext = open.bridge.hostContext()
            assertEquals(McpAppHostDisplayMode.INLINE, lightContext.displayMode)
            assertEquals(
                listOf(McpAppHostDisplayMode.INLINE, McpAppHostDisplayMode.FULLSCREEN),
                lightContext.availableDisplayModes,
            )
            assertEquals(360, lightContext.containerWidth)
            assertNull(lightContext.containerHeight)
            assertEquals(MCP_APP_INLINE_MAX_HEIGHT_DP, lightContext.containerMaxHeight)
            assertEquals("light", lightContext.theme)
            val expectedLightVars = mobileHtmlRenderTheme(GoatTokens.LightColors).variables
            assertEquals(expectedLightVars["--background"], lightContext.styleVariables["--color-background-primary"])
            assertEquals(expectedLightVars["--card"], lightContext.styleVariables["--color-background-secondary"])
            assertEquals(expectedLightVars["--foreground"], lightContext.styleVariables["--color-text-primary"])
            assertEquals(expectedLightVars["--border"], lightContext.styleVariables["--color-border-primary"])
            assertEquals(expectedLightVars["--font-sans"], lightContext.styleVariables["--font-sans"])
            assertEquals(expectedLightVars["--font-mono"], lightContext.styleVariables["--font-mono"])
            assertEquals(expectedLightVars["--radius"], lightContext.styleVariables["--border-radius-md"])
            assertEquals(22, lightContext.styleVariables.size)
            assertEquals("en-US", lightContext.locale)
            assertEquals("UTC", lightContext.timeZone)
            assertEquals("t3-code/${BuildConfig.VERSION_NAME}", lightContext.userAgent)
            assertEquals("mobile", lightContext.platform)
            assertTrue(lightContext.touch)
            assertFalse(lightContext.hover)

            // Mutate theme, container width, locale and timeZone -> same bridge must return fresh context.
            darkTheme = true
            widthDp = 420
            Locale.setDefault(Locale.KOREA)
            TimeZone.setDefault(TimeZone.getTimeZone("Asia/Seoul"))
            composeHost.pumpFrames()

            assertEquals("Theme/size change must not reopen session", 1, host.openCalls.size)
            val darkContext = open.bridge.hostContext()
            assertEquals(McpAppHostDisplayMode.INLINE, darkContext.displayMode)
            assertEquals(420, darkContext.containerWidth)
            assertNull(darkContext.containerHeight)
            assertEquals(MCP_APP_INLINE_MAX_HEIGHT_DP, darkContext.containerMaxHeight)
            assertEquals("dark", darkContext.theme)
            val expectedDarkVars = mobileHtmlRenderTheme(GoatTokens.DarkColors).variables
            assertEquals(expectedDarkVars["--background"], darkContext.styleVariables["--color-background-primary"])
            assertNotEquals(
                lightContext.styleVariables["--color-background-primary"],
                darkContext.styleVariables["--color-background-primary"],
            )
            assertEquals("ko-KR", darkContext.locale)
            assertEquals("Asia/Seoul", darkContext.timeZone)
        } finally {
            composeHost.dispose()
        }

        // Non-descendant conversationThreadId falls back to source threadId via host.conversationThreadFor.
        val fallbackHost = RecordingMcpAppHost(forkParentMap = mapOf("t-unrelated" to "t-other"))
        val fallbackComposeHost = McpAppTestComposeHost()
        try {
            fallbackComposeHost.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides makeMcpAppTestNavigator(),
                        LocalThreadWidgetVisibility provides MobileWidgetVisibility(visible = true, sizeVisible = 200f),
                    ) {
                        Box(Modifier.width(360.dp)) {
                            ThreadMcpAppInline(
                                environmentId = "env-1",
                                threadId = "t-source",
                                conversationThreadId = "t-unrelated",
                                itemId = "item-fallback",
                                revision = null,
                                host = fallbackHost,
                            )
                        }
                    }
                }
            }
            fallbackComposeHost.pumpFrames()
            assertEquals("t-source", fallbackHost.openCalls.single().conversationThreadId)
        } finally {
            fallbackComposeHost.dispose()
        }
    }

    @Test
    fun fullscreenOpensSessionWithValidatedConversationThreadAndFreshHostContext() {
        Locale.setDefault(Locale.US)
        TimeZone.setDefault(TimeZone.getTimeZone("America/Los_Angeles"))

        val host = RecordingMcpAppHost(forkParentMap = mapOf("t-fork" to "t-source"))
        val navigator = makeMcpAppTestNavigator()
        val route = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-fs-1",
            conversationThreadId = "t-fork",
            revision = "rev-9",
        )
        navigator.navigate(route)

        var darkTheme by mutableStateOf(false)
        var boxWidthDp by mutableStateOf(390)
        var boxHeightDp by mutableStateOf(780)

        val composeHost = McpAppTestComposeHost()
        try {
            composeHost.setContent {
                GoatNativeTheme(darkTheme = darkTheme) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.fillMaxSize()) {
                            Box(Modifier.size(boxWidthDp.dp, boxHeightDp.dp)) {
                                McpAppFullscreenScreen(route = route, host = host)
                            }
                        }
                    }
                }
            }

            composeHost.pumpFrames()
            assertEquals(1, host.openCalls.size)
            val open = host.openCalls.single()
            assertEquals("env-1", open.environmentId)
            assertEquals("t-source", open.threadId)
            assertEquals("t-fork", open.conversationThreadId)
            assertEquals("item-fs-1", open.itemId)

            val firstContext = open.bridge.hostContext()
            assertEquals(McpAppHostDisplayMode.FULLSCREEN, firstContext.displayMode)
            assertEquals(
                listOf(McpAppHostDisplayMode.INLINE, McpAppHostDisplayMode.FULLSCREEN),
                firstContext.availableDisplayModes,
            )
            assertEquals(390, firstContext.containerWidth)
            assertNotNull(firstContext.containerHeight)
            assertTrue("Fullscreen height must be positive", firstContext.containerHeight!! > 0)
            assertTrue("Fullscreen body height must exclude header", firstContext.containerHeight!! < 780)
            assertNull("Fullscreen must not set containerMaxHeight", firstContext.containerMaxHeight)
            assertEquals("light", firstContext.theme)
            assertEquals(22, firstContext.styleVariables.size)
            assertEquals("en-US", firstContext.locale)
            assertEquals("America/Los_Angeles", firstContext.timeZone)
            assertEquals("t3-code/${BuildConfig.VERSION_NAME}", firstContext.userAgent)
            assertEquals("mobile", firstContext.platform)
            assertTrue(firstContext.touch)
            assertFalse(firstContext.hover)

            // Change theme, dimensions, locale and timezone -> fresh read on same bridge.
            darkTheme = true
            boxWidthDp = 430
            boxHeightDp = 860
            Locale.setDefault(Locale.JAPAN)
            TimeZone.setDefault(TimeZone.getTimeZone("Asia/Tokyo"))
            composeHost.pumpFrames()

            assertEquals("Theme/size change must not reopen fullscreen session", 1, host.openCalls.size)
            val updatedContext = open.bridge.hostContext()
            assertEquals(McpAppHostDisplayMode.FULLSCREEN, updatedContext.displayMode)
            assertEquals(430, updatedContext.containerWidth)
            assertTrue(updatedContext.containerHeight!! > firstContext.containerHeight!!)
            assertNull(updatedContext.containerMaxHeight)
            assertEquals("dark", updatedContext.theme)
            assertEquals("ja-JP", updatedContext.locale)
            assertEquals("Asia/Tokyo", updatedContext.timeZone)
        } finally {
            composeHost.dispose()
        }

        // Non-descendant conversationThreadId falls back to source threadId in fullscreen too.
        val fallbackHost = RecordingMcpAppHost(forkParentMap = mapOf("t-bad" to "t-other"))
        val fallbackNav = makeMcpAppTestNavigator()
        val fallbackRoute = GoatRoute.ThreadMcpApp(
            ref = GoatThreadRef("env-1", "t-source"),
            itemId = "item-fs-fallback",
            conversationThreadId = "t-bad",
            revision = null,
        )
        fallbackNav.navigate(fallbackRoute)
        val fallbackComposeHost = McpAppTestComposeHost()
        try {
            fallbackComposeHost.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides fallbackNav) {
                        Box(Modifier.size(390.dp, 780.dp)) {
                            McpAppFullscreenScreen(route = fallbackRoute, host = fallbackHost)
                        }
                    }
                }
            }
            fallbackComposeHost.pumpFrames()
            assertEquals("t-source", fallbackHost.openCalls.single().conversationThreadId)
        } finally {
            fallbackComposeHost.dispose()
        }
    }

    @Test
    fun styleVariablesAndUserAgentMatchRn() {
        val lightTheme = mobileHtmlRenderTheme(GoatTokens.LightColors)
        val vars = mcpAppStyleVariables(lightTheme.variables)
        assertEquals(22, vars.size)
        assertEquals(lightTheme.variables["--background"], vars["--color-background-primary"])
        assertEquals(lightTheme.variables["--card"], vars["--color-background-secondary"])
        assertEquals(lightTheme.variables["--muted"], vars["--color-background-tertiary"])
        assertEquals(lightTheme.variables["--foreground"], vars["--color-background-inverse"])
        assertEquals(lightTheme.variables["--info"], vars["--color-background-info"])
        assertEquals(lightTheme.variables["--destructive-surface"], vars["--color-background-danger"])
        assertEquals(lightTheme.variables["--warning-surface"], vars["--color-background-warning"])
        assertEquals(lightTheme.variables["--foreground"], vars["--color-text-primary"])
        assertEquals(lightTheme.variables["--muted-foreground"], vars["--color-text-secondary"])
        assertEquals(lightTheme.variables["--muted-foreground"], vars["--color-text-tertiary"])
        assertEquals(lightTheme.variables["--background"], vars["--color-text-inverse"])
        assertEquals(lightTheme.variables["--info-foreground"], vars["--color-text-info"])
        assertEquals(lightTheme.variables["--destructive-foreground"], vars["--color-text-danger"])
        assertEquals(lightTheme.variables["--success-foreground"], vars["--color-text-success"])
        assertEquals(lightTheme.variables["--warning-foreground"], vars["--color-text-warning"])
        assertEquals(lightTheme.variables["--border"], vars["--color-border-primary"])
        assertEquals(lightTheme.variables["--input"], vars["--color-border-secondary"])
        assertEquals(lightTheme.variables["--destructive"], vars["--color-border-danger"])
        assertEquals(lightTheme.variables["--ring"], vars["--color-ring-primary"])
        assertEquals(lightTheme.variables["--font-sans"], vars["--font-sans"])
        assertEquals(lightTheme.variables["--font-mono"], vars["--font-mono"])
        assertEquals(lightTheme.variables["--radius"], vars["--border-radius-md"])

        assertEquals("t3-code/2.3.4", mcpAppUserAgent("2.3.4"))
        assertEquals("t3-code/0.0.0", mcpAppUserAgent("   "))
    }

    @Test
    fun mcpAppActiveSessionBodyHasNoDefaultCallbacks() {
        val surfaceClass = Class.forName("si.goat.mobile.features.devtools.mcpapp.McpAppSessionSurfaceKt")
        val bodyMethods = surfaceClass.declaredMethods.filter { it.name == "McpAppActiveSessionBody" }
        assertEquals("Expected one McpAppActiveSessionBody method", 1, bodyMethods.size)
        val paramTypes = bodyMethods.single().parameterTypes
        val composerIdx = paramTypes.indexOfFirst { it == Composer::class.java }
        assertTrue("Expected Compose Composer parameter", composerIdx >= 0)
        val trailingIntParams = paramTypes.drop(composerIdx + 1)
        val expectedChangedInts = ((composerIdx + 9) / 10).coerceAtLeast(1)
        assertEquals(
            "McpAppActiveSessionBody must not declare default parameters (expected only $expectedChangedInts \$changed int(s), got ${trailingIntParams.size})",
            expectedChangedInts,
            trailingIntParams.size,
        )
        assertTrue(
            "McpAppActiveSessionBody must not declare Kotlin \$default bridge",
            surfaceClass.declaredMethods.none { it.name == "McpAppActiveSessionBody\$default" },
        )
    }
}
