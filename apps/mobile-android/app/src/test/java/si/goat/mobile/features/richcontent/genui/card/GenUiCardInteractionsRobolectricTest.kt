package si.goat.mobile.features.richcontent.genui.card

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.input.ImeAction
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
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.clickTag
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.collectSemanticsNodes
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.findByTag
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.fullCardJson
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.makeNavigator
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.stubHost
import si.goat.mobile.features.richcontent.genui.card.GenUiCardTestFixtures.textOf
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Robolectric Compose interaction tests for GenUI cards: `text_input` IME submit gating,
 * `cardId` change state/feedback reset, slider stepping/clamping and accessibility actions,
 * and default `open_file` gating against `GoatRouteName.ThreadFile` registration.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GenUiCardInteractionsRobolectricTest {

    @org.junit.After
    fun drainMainLooper() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun textInputSubmitGatingFiresOnlyWhenAllowedAndSingleLine() {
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
                                code = fullCardJson(),
                                isFinal = true,
                                onFollowUp = { followUps.add(it) },
                            )
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val field = findByTag(nodes, "genui-text_input-field-input")!!
            assertEquals(ImeAction.Send, field.config.getOrNull(SemanticsProperties.ImeAction))
            val imeAction = field.config.getOrNull(SemanticsActions.OnImeAction)?.action
            assertNotNull("Expected IME action on single-line text_input with submitIntentId", imeAction)
            imeAction!!.invoke()
            assertEquals(listOf("Deploy staging: Ready"), followUps)
        } finally {
            controller.pause().stop().destroy()
        }

        val gatedController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = gatedController.get()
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
            val field = findByTag(nodes, "genui-text_input-field-input")!!
            assertEquals(ImeAction.Default, field.config.getOrNull(SemanticsProperties.ImeAction))
            field.config.getOrNull(SemanticsActions.OnImeAction)?.action?.invoke()
            assertEquals(1, followUps.size)
        } finally {
            gatedController.pause().stop().destroy()
        }
    }

    @Test
    fun cardIdChangeResetsLocalStateAndFeedback() {
        val codeState = mutableStateOf(fullCardJson(cardId = "card-a"))
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(code = codeState.value, isFinal = true)
                        }
                    }
                }
            }
            var nodes = collectSemanticsNodes(activity.window.decorView)
            clickTag(nodes, "genui-node-button-set-prod")
            clickTag(nodes, "genui-node-button-copy")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertEquals("Env production total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))
            assertNotNull(findByTag(nodes, "genui-card-feedback"))

            codeState.value = fullCardJson(cardId = "card-b")
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertNotNull(findByTag(nodes, "genui-card-card-b"))
            assertEquals("Env staging total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))
            assertNull("Feedback must clear when cardId changes", findByTag(nodes, "genui-card-feedback"))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun sliderStepsAndClampsViaButtonsAndAccessibilityActions() {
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
            var nodes = collectSemanticsNodes(activity.window.decorView)
            assertEquals("Env staging total=2", textOf(findByTag(nodes, "genui-node-text-summary")!!))

            repeat(5) {
                clickTag(nodes, "genui-slider-inc-slider")
                nodes = collectSemanticsNodes(activity.window.decorView)
            }
            assertEquals("Env staging total=5", textOf(findByTag(nodes, "genui-node-text-summary")!!))

            val track = findByTag(nodes, "genui-slider-track-slider")!!
            val actions = track.config.getOrNull(SemanticsActions.CustomActions).orEmpty()
            val decrement = actions.firstOrNull { it.label == "decrement" }
            assertNotNull("Expected decrement accessibility action on slider", decrement)
            decrement!!.action()
            nodes = collectSemanticsNodes(activity.window.decorView)
            assertEquals("Env staging total=4", textOf(findByTag(nodes, "genui-node-text-summary")!!))

            repeat(6) {
                clickTag(nodes, "genui-slider-dec-slider")
                nodes = collectSemanticsNodes(activity.window.decorView)
            }
            assertEquals("Env staging total=0", textOf(findByTag(nodes, "genui-node-text-summary")!!))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun openFileDefaultIsDisabledWhenThreadFileUnregisteredAndNavigatesWhenRegistered() {
        val scope = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = "thr-42",
            machineLabel = "Mac",
        )

        val unregisteredNav = makeNavigator(registerThreadFile = false)
        val c1 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c1.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides unregisteredNav) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(400.dp)) {
                                GenUiCardHost(code = fullCardJson(), isFinal = true)
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertTrue(
                "open_file must stay disabled when ThreadFile route is unregistered",
                SemanticsProperties.Disabled in findByTag(nodes, "genui-node-button-open")!!.config,
            )
            assertNull(unregisteredNav.topRoute)
        } finally {
            c1.pause().stop().destroy()
        }

        val registeredNav = makeNavigator(registerThreadFile = true)
        val c2 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c2.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides registeredNav) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(400.dp)) {
                                GenUiCardHost(code = fullCardJson(), isFinal = true)
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val openButton = findByTag(nodes, "genui-node-button-open")!!
            assertFalse(SemanticsProperties.Disabled in openButton.config)
            openButton.config[SemanticsActions.OnClick].action!!.invoke()
            assertEquals(
                GoatRoute.ThreadFile(
                    scope = GoatFilesScope(environmentId = "env-1", threadId = "thr-42"),
                    path = listOf("src", "index.ts"),
                    line = 12,
                ),
                registeredNav.topRoute,
            )
        } finally {
            c2.pause().stop().destroy()
        }
    }

    @Test
    fun extremeRangeSliderRendersAndStepsWithoutNaNCrash() {
        val extremeJson = """
            {
              "version": 1,
              "cardId": "extreme-slider",
              "initialState": { "v": 1e308 },
              "root": {
                "type": "slider",
                "id": "wide",
                "label": "Wide",
                "stateKey": "v",
                "min": -1e308,
                "max": 1e308,
                "step": 1e308
              }
            }
        """.trimIndent()
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(code = extremeJson, isFinal = true)
                        }
                    }
                }
            }
            var nodes = collectSemanticsNodes(activity.window.decorView)
            val track = findByTag(nodes, "genui-slider-track-wide")!!
            val rangeInfo = track.config.getOrNull(SemanticsProperties.ProgressBarRangeInfo)!!
            assertTrue(rangeInfo.current.isFinite())
            assertTrue(rangeInfo.range.start.isFinite() && rangeInfo.range.endInclusive.isFinite())

            clickTag(nodes, "genui-slider-inc-wide")
            clickTag(nodes, "genui-slider-dec-wide")
            nodes = collectSemanticsNodes(activity.window.decorView)
            val afterTrack = findByTag(nodes, "genui-slider-track-wide")!!
            assertEquals("0", afterTrack.config.getOrNull(SemanticsProperties.StateDescription))
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun horizontalStackSharesWidthAcrossBlockChildrenAndAppliesFlowRowAlign() {
        val stackJson = """
            {
              "version": 1,
              "cardId": "h-stack",
              "root": {
                "type": "stack",
                "id": "root",
                "children": [
                  {
                    "type": "stack",
                    "id": "row",
                    "direction": "horizontal",
                    "gap": "compact",
                    "children": [
                      { "type": "metric", "id": "m1", "label": "One", "value": "10" },
                      { "type": "metric", "id": "m2", "label": "Two", "value": "20" }
                    ]
                  },
                  {
                    "type": "stack",
                    "id": "wrap-end",
                    "direction": "horizontal",
                    "wrap": true,
                    "align": "end",
                    "gap": "compact",
                    "children": [
                      { "type": "badge", "id": "tall", "label": "Tall badge" },
                      { "type": "text", "id": "short", "text": "Bottom" }
                    ]
                  }
                ]
              }
            }
        """.trimIndent()
        val navigator = makeNavigator(registerThreadFile = false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(code = stackJson, isFinal = true)
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val m1 = findByTag(nodes, "genui-node-metric-m1")!!
            val m2 = findByTag(nodes, "genui-node-metric-m2")!!
            assertTrue("First horizontal block child must have width > 0", m1.boundsInRoot.width > 0f)
            assertTrue("Second horizontal block child must not collapse to 0", m2.boundsInRoot.width > 0f)
            assertTrue("Block siblings must sit side by side", m1.boundsInRoot.right <= m2.boundsInRoot.left + 1f)

            val tall = findByTag(nodes, "genui-node-badge-tall")!!
            val short = findByTag(nodes, "genui-node-text-short")!!
            assertTrue(
                "FlowRow align=end must align shorter child to the bottom of the line",
                short.boundsInRoot.bottom >= tall.boundsInRoot.bottom - 1f,
            )
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun openFileScopeHandlerWorksWithoutThreadFileAndRespectsCanOperateHost() {
        val opened = mutableListOf<Pair<String, Int?>>()
        val scope = RichContentScope(
            host = stubHost,
            environmentId = "env-1",
            threadId = null,
            machineLabel = "Mac",
            onGenUiOpenFile = { path, line -> opened.add(path to line) },
        )
        val unregisteredNav = makeNavigator(registerThreadFile = false)
        val c1 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c1.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides unregisteredNav) {
                        ProvideRichContent(scope) {
                            Box(Modifier.width(400.dp)) {
                                GenUiCardHost(code = fullCardJson(), isFinal = true)
                            }
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            val openButton = findByTag(nodes, "genui-node-button-open")!!
            assertFalse(SemanticsProperties.Disabled in openButton.config)
            clickTag(nodes, "genui-node-button-open")
            assertEquals(listOf("src/index.ts" to 12), opened)
        } finally {
            c1.pause().stop().destroy()
        }

        val c2 = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = c2.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(LocalGoatNavigator provides unregisteredNav) {
                        Box(Modifier.width(400.dp)) {
                            GenUiCardHost(
                                code = fullCardJson(),
                                isFinal = true,
                                canOperateHost = false,
                                onOpenFile = { path, line -> opened.add(path to line) },
                            )
                        }
                    }
                }
            }
            val nodes = collectSemanticsNodes(activity.window.decorView)
            assertTrue(
                "canOperateHost = false must still disable explicit onOpenFile",
                SemanticsProperties.Disabled in findByTag(nodes, "genui-node-button-open")!!.config,
            )
            assertEquals(1, opened.size)
        } finally {
            c2.pause().stop().destroy()
        }
    }
}
