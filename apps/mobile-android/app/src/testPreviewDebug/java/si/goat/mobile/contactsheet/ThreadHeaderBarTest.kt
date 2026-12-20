package si.goat.mobile.contactsheet

import android.content.ClipboardManager
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatHapticCue
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/**
 * Robolectric Compose verification for the thread header bar mounted in [ThreadDetailScreen]:
 * overflow opens "Thread actions", Copy thread writes the chip to the clipboard with a light
 * haptic, Find in thread reveals the ConversationFindBar, and no legacy "Diff" / "PRs" text
 * remains anywhere on the screen.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderBarTest {

    private val ui = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun configureChoreographer() {
        // Compose Popup polls withInfiniteAnimationFrameNanos via Choreographer.postFrameCallback;
        // a 16ms post-frame delay stops PausedLooper.idleFor from spinning infinitely in Robolectric.
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allScreenLabels(): List<String> {
        fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        fun collect(node: SemanticsNode): List<String> =
            ui.labelsOf(node) + node.children.flatMap(::collect)
        return ui.rootViews().flatMap { root ->
            composeRoots(root).flatMap { owner ->
                owner.measureAndLayoutForTest()
                collect(owner.semanticsOwner.rootSemanticsNode)
            }
        }
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun threadHeaderOverflowCopyFindAndLegacyStripRemoval() {
        val client = PreviewGoatCoreClient()
        val haptics = RecordingGoatHapticEngine()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            CompositionLocalProvider(
                LocalGoatHaptics provides haptics,
                LocalGoatNavigator provides navigator,
            ) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    ThreadDetailScreen(
                        threadId = "thread-pen-relay",
                        coreClient = client,
                        onNavigateBack = {},
                    )
                }
            }
        }
        ui.settle()

        // No "Diff", "PRs", "Waiting for core runtime", or "· Streaming" text anywhere on screen.
        val labels = allScreenLabels()
        assertFalse("Unexpected Diff text on screen: $labels", labels.any { it.contains("Diff") })
        assertFalse("Unexpected PRs text on screen: $labels", labels.any { it.contains("PRs") })
        assertFalse(
            "Unexpected legacy header text: $labels",
            labels.any { it.contains("Waiting for core runtime") || it.contains("· Streaming") },
        )
        ui.assertShows("Back")
        ui.assertShows("goat · cc-03 (Linux Builder)")

        // Overflow opens an anchored menu titled "Thread actions".
        ui.click("Thread actions")
        ui.assertShows("Thread actions")
        ui.assertShows("Copy thread")
        ui.assertShows("Find in thread")

        // Copy thread writes the composer-context thread chip to clipboard with a light haptic.
        ui.click("Copy thread")
        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        val clip = clipboard?.primaryClip
        assertNotNull("Expected clipboard clip after Copy thread", clip)
        val copiedText = clip!!.getItemAt(0).text?.toString().orEmpty()
        assertTrue(
            "Expected thread chip markdown, got: $copiedText",
            copiedText.contains("goat-context://v1/thread/thread_thread-pen-relay"),
        )
        assertTrue("Expected thread title in chip, got: $copiedText", copiedText.contains("Pen relay"))
        assertEquals(listOf(GoatHapticCue.LIGHT_TAP), haptics.dispatchedCues)

        // Find in thread shows the ConversationFindBar inside the feed container.
        ui.click("Thread actions")
        ui.click("Find in thread")
        ui.assertShows("Find in thread")
        ui.assertShows("Close find")

        controller.pause().stop().destroy()
    }
}
