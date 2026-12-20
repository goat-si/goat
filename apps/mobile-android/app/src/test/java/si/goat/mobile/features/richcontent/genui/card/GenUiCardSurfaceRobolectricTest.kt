package si.goat.mobile.features.richcontent.genui.card

import android.content.ClipboardManager
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.time.Duration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.WithWindowWidth
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.clickTag
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.collectSemanticsNodes
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.findByTag
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.fullCardJson
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.hasWebView
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.makeNavigator
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.textOf
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Robolectric Compose parity suite for [GenUiCardHost] and [GenUiCardSurface], porting RN
 * `GenUiCardSurface.test.tsx` (all 22 node kinds, all 5 binding kinds, 379dp/380dp grid clamp,
 * all 8 intents + feedback + dismiss/restore, disabled gating, streaming preview/fallback, and
 * unsafe `open_file` path rejection).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GenUiCardSurfaceRobolectricTest {

    @org.junit.After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun rendersAll22NodeKindsAndEvaluatesAllFiveBindingKindsWithoutWebView() {
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        WithWindowWidth(400) {
                            Box(Modifier.width(400.dp)) {
                                GenUiCardHost(code = fullCardJson(), isFinal = true)
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val expectedTags = listOf(
                "genui-node-stack-root",
                "genui-node-section-section",
                "genui-node-divider-divider",
                "genui-node-spacer-spacer",
                "genui-node-tabs-tabs",
                "genui-node-heading-heading",
                "genui-node-text-summary",
                "genui-node-badge-badge",
                "genui-node-metric-metric",
                "genui-node-key_value-key_value",
                "genui-node-table-table",
                "genui-node-code-code",
                "genui-node-progress-progress",
                "genui-node-callout-callout",
                "genui-node-list-list",
                "genui-node-button-send",
                "genui-node-text_input-input",
                "genui-node-select-select",
                "genui-node-toggle-toggle",
                "genui-node-slider-slider",
                "genui-node-radio_group-radio_group",
                "genui-grid-grid-4",
            )
            for (tag in expectedTags) {
                assertNotNull("Expected node with tag '$tag'", findByTag(nodes, tag))
            }
            assertEquals("Env staging total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))
            assertFalse("GenUI card must never instantiate a WebView", hasWebView(activity.window.decorView))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun clampsFourGridColumnsToTwoAt379DpAndRestoresFourAt380Dp() {
        val widthState = mutableIntStateOf(379)
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        WithWindowWidth(widthState.intValue) {
                            Box(Modifier.width(widthState.intValue.dp)) {
                                GenUiCardHost(code = fullCardJson(), isFinal = true)
                            }
                        }
                    }
                }
            }
            val narrowNodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull("Expected 2-column clamp at 379dp", findByTag(narrowNodes, "genui-grid-grid-2"))
            assertNull(findByTag(narrowNodes, "genui-grid-grid-4"))

            widthState.intValue = 380
            val wideNodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull("Expected 4 columns restored at 380dp", findByTag(wideNodes, "genui-grid-grid-4"))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun firesAllEightIntentsOnlyFromGesturesWithCopyAndResetFeedbackAndDismissRestore() {
        val followUps = mutableListOf<String>()
        val prefills = mutableListOf<String>()
        val openedFiles = mutableListOf<Pair<String, Int?>>()
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(
                                code = fullCardJson(),
                                isFinal = true,
                                onFollowUp = { followUps.add(it) },
                                onComposerPrefill = {
                                    prefills.add(it)
                                    true
                                },
                                onOpenFile = { path, line -> openedFiles.add(path to line) },
                            )
                        }
                    }
                }
            }
            var nodes = collectSemanticsNodes(activity.window.decorView)
            assertTrue(followUps.isEmpty())
            assertTrue(prefills.isEmpty())
            assertTrue(openedFiles.isEmpty())

            clickTag(nodes, "genui-node-button-propose")
            assertEquals(listOf("pnpm test staging"), prefills)
            assertTrue(followUps.isEmpty())

            clickTag(nodes, "genui-node-button-send")
            assertEquals("Deploy staging: Ready", followUps.last())

            clickTag(nodes, "genui-node-button-submit")
            assertEquals("Release approval\n- env: staging\n- approved: true", followUps.last())

            clickTag(nodes, "genui-node-button-open")
            assertEquals(listOf("src/index.ts" to 12), openedFiles)

            clickTag(nodes, "genui-node-button-copy")
            nodes = collectSemanticsNodes(activity.window.decorView)
            val clipboard = activity.getSystemService(ClipboardManager::class.java)
            assertEquals("ENV=staging", clipboard?.primaryClip?.getItemAt(0)?.text?.toString())
            val copiedFeedback = findByTag(nodes, "genui-card-feedback")
            assertNotNull("Expected polite feedback after copy_text", copiedFeedback)
            assertEquals("Copied", textOf(copiedFeedback!!))
            assertEquals(LiveRegionMode.Polite, copiedFeedback.config.getOrNull(SemanticsProperties.LiveRegion))

            clickTag(nodes, "genui-node-button-set-prod")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertEquals("Env production total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))

            clickTag(nodes, "genui-node-button-reset")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertEquals("Env staging total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))
            assertEquals("Reset", textOf(findByTag(nodes, "genui-card-feedback")!!))

            clickTag(nodes, "genui-node-button-dismiss-intent")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(findByTag(nodes, "genui-card-dismissed"))
            assertNull(findByTag(nodes, "genui-card-release-gate"))

            clickTag(nodes, "genui-card-restore")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(findByTag(nodes, "genui-card-release-gate"))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun disablesIntentsWithoutHandlerInsteadOfLeavingDeadButtons() {
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(code = fullCardJson(), isFinal = true)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            for (id in listOf("send", "submit", "propose", "open")) {
                val button = findByTag(nodes, "genui-node-button-$id")!!
                assertTrue(
                    "Button '$id' must be disabled when no handler is wired",
                    SemanticsProperties.Disabled in button.config,
                )
            }
            for (id in listOf("copy", "set-prod", "reset", "dismiss-intent")) {
                val button = findByTag(nodes, "genui-node-button-$id")!!
                assertFalse(
                    "Card-local button '$id' must stay enabled without screen callbacks",
                    SemanticsProperties.Disabled in button.config,
                )
            }
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun holdsNonInteractiveStreamingPreviewAndDiscardsOnInvalidFinal() {
        val codeState = mutableStateOf("""{"version":1""")
        val isFinalState = mutableStateOf(false)
        val followUps = mutableListOf<String>()
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(
                                code = codeState.value,
                                isFinal = isFinalState.value,
                                title = "Release",
                                onFollowUp = { followUps.add(it) },
                                fallback = { Text("read-only code", modifier = Modifier.testTag("genui-fallback")) },
                            )
                        }
                    }
                }
            }
            var nodes = collectSemanticsNodes(activity.window.decorView)
            val skeleton = findByTag(nodes, "genui-card-skeleton")
            assertNotNull(skeleton)
            assertEquals("Release - Preparing", textOf(skeleton!!))

            codeState.value = fullCardJson()
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(findByTag(nodes, "genui-card-release-gate"))
            assertTrue(SemanticsProperties.Disabled in findByTag(nodes, "genui-node-button-send")!!.config)
            assertTrue(SemanticsProperties.Disabled in findByTag(nodes, "genui-card-dismiss")!!.config)

            codeState.value = """{"version":1"""
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(findByTag(nodes, "genui-card-release-gate"))
            assertTrue(followUps.isEmpty())

            codeState.value = "not-json"
            isFinalState.value = true
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNull(findByTag(nodes, "genui-card-release-gate"))
            assertNotNull(findByTag(nodes, "genui-fallback"))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun rejectsUnsafeOpenFilePathsAndRendersFallback() {
        val navigator = makeNavigator(registerThreadFile = false)
        for (unsafe in listOf("../x", "/etc/passwd", "file:x", "C:foo", "a/./b", "~/secret")) {
            val opened = mutableListOf<String>()
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = false) {
                        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                            Box(Modifier.width(400.dp)) {
                                GenUiCardHost(
                                    code = fullCardJson(openFilePath = unsafe),
                                    isFinal = true,
                                    onOpenFile = { path, _ -> opened.add(path) },
                                    fallback = { Text("fallback", modifier = Modifier.testTag("genui-fallback")) },
                                )
                            }
                        }
                    }
                }
                val nodes = collectSemanticsNodes(activity.window.decorView)
                assertNotNull("Unsafe path '$unsafe' must render fallback", findByTag(nodes, "genui-fallback"))
                assertTrue("Unsafe path '$unsafe' must never invoke onOpenFile", opened.isEmpty())
            } finally {
                controller.pause().stop().destroy()
            }
        }
    }
}
