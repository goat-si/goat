package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.view.View
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.core.content.ContextCompat
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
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
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.R
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Focused Robolectric regression coverage for the four Android 15 vs RN golden fixes:
 * - P0-1: NewTaskDraftScreen viewport containment, seeded project/model hero, workspace+branch controls,
 *   and rounded floating GoatComposerCapsule.
 * - P0-2: ThreadDetail non-overlapping Wave11F preview pills, pinned visible composer above/below
 *   capped scrollable approval+question cards, and unified RN-order header trailing pill.
 * - P1-1: Inbox Grouped/Focus segmented track, registered clock Decision history action, and machine groups.
 * - P1-2: Library Memory icon-only Refresh action, flat memory rows, and 3-line Threads dock icon.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AndroidGoldenFixesRobolectricTest {
    private val driver = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        driver.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun allFourGoldenFixesHoldInSeededDemoShell() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        try {
            driver.settle()
            activity.window.decorView.findFocus()?.clearFocus()
            val metrics = Resources.getSystem().displayMetrics
            val viewportWidth = metrics.widthPixels.toFloat()
            val viewportHeight = metrics.heightPixels.toFloat()

            // P1-2 (dock): Threads tab references ic_goat_threads and loads cleanly.
            assertEquals(R.drawable.ic_goat_threads, WorkspaceTab.THREADS.iconRes)
            assertNotNull(ContextCompat.getDrawable(activity, R.drawable.ic_goat_threads))

            // P0-1: NewTaskDraftScreen renders seeded hero, Local/branch controls, and floating composer within viewport.
            driver.click("Threads")
            driver.click("New thread")
            driver.assertShows("What should we build")
            driver.assertShows("on Mac Studio (Office)")
            driver.assertShows("Local")
            driver.assertShows("Branch: goat2")
            driver.assertShows("Add attachment")
            driver.assertShows("Ask anything")
            driver.assertShows("Send message")
            assertTrue(
                "Seeded demo draft must not fall into NoModelDraft",
                allLabels().none { it.contains("has no model available") },
            )
            for (label in listOf("New thread", "Terminal", "Files", "Git", "Local", "Add attachment", "Send message")) {
                val rect = requireBounds(label)
                assertTrue("$label left (${rect.left}) must be >= 0", rect.left >= -1f)
                assertTrue("$label right (${rect.right}) must fit within viewport $viewportWidth", rect.right <= viewportWidth + 1f)
            }
            // Branch switching to main works from Local workspace controls.
            driver.click("Branch: goat2")
            driver.click("main")
            driver.assertShows("Branch: main")
            activity.onBackPressedDispatcher.onBackPressed()
            driver.settle()

            // P0-2: ThreadDetail header unified RN-order pill, non-overlapping Wave11F chips, and pinned composer.
            driver.click("M3-B Android 4-screen interactive MVP")
            driver.assertShows("Thread actions")
            driver.assertShows("Open terminal")
            driver.assertShows("Open files")
            driver.assertShows("Open git controls")
            val actionsRect = requireBounds("Thread actions")
            val terminalRect = requireBounds("Open terminal")
            val filesRect = requireBounds("Open files")
            val gitRect = requireBounds("Open git controls")
            assertTrue(
                "Header pill must follow RN order [actions, terminal, folder, branch]: " +
                    "actions=${actionsRect.left}, term=${terminalRect.left}, files=${filesRect.left}, git=${gitRect.left}",
                actionsRect.left < terminalRect.left &&
                    terminalRect.left < filesRect.left &&
                    filesRect.left < gitRect.left,
            )
            assertTrue("Header pill must fit within viewport width", gitRect.right <= viewportWidth + 1f)

            // Docked browser live-view strip and preview pills must not overlap feed text or each other.
            val feedTextRect = requireBounds("Streaming live verification summary")
            val browserCardRect = requireBounds("Open live view")
            val deviceChipRect = requireBounds("View device")
            val browserChipRect = requireBounds("View 2 browser tabs")
            assertFalse(
                "Browser live-view strip ($browserCardRect) must not overlap feed text ($feedTextRect)",
                browserCardRect.overlaps(feedTextRect),
            )
            assertFalse(
                "Device preview chip ($deviceChipRect) must not overlap feed text ($feedTextRect)",
                deviceChipRect.overlaps(feedTextRect),
            )
            assertFalse(
                "Device preview chip ($deviceChipRect) must not overlap browser live-view strip ($browserCardRect)",
                deviceChipRect.overlaps(browserCardRect),
            )
            assertFalse(
                "Browser preview chip ($browserChipRect) must not overlap browser live-view strip ($browserCardRect)",
                browserChipRect.overlaps(browserCardRect),
            )
            assertEquals(
                "Only one docked Open live view action should render (no stacked clipped cards)",
                1,
                allLabels().count { it == "Open live view" },
            )

            // Unified single-row composer stays pinned and visible within viewport while approval & question coexist.
            driver.assertShows("Allow once")
            driver.assertShows("Add attachment")
            driver.assertShows("Decline with feedback")
            driver.assertShows("Stop run")
            assertTrue(
                "Legacy Message GOAT 2 placeholder must not appear",
                allLabels().none { it.contains("Message GOAT 2") },
            )
            val stopRect = requireBounds("Stop run")
            assertTrue(
                "Composer action button (${stopRect.bottom}) must stay visible within viewport height $viewportHeight",
                stopRect.bottom <= viewportHeight + 1f && stopRect.top >= 0f,
            )
            val feedBottom = minOf(browserCardRect.top, deviceChipRect.top)
            assertTrue(
                "Feed must retain visible space above docked preview strip (feed text bottom=${feedTextRect.bottom}, strip top=$feedBottom)",
                feedTextRect.top >= 0f && feedTextRect.bottom <= feedBottom + 1f,
            )
            activity.onBackPressedDispatcher.onBackPressed()
            driver.settle()

            // P1-1: Inbox clock header action, Grouped/Focus segmented tabs, and machine groups.
            driver.click(driver.labelStartingWith("Inbox"))
            driver.assertShows("Decision history")
            driver.assertShows("Grouped")
            driver.assertShows("Focus")
            driver.assertShows("Mac Studio (Office)")
            driver.click("Focus")
            driver.assertShows("1 of 5")
            driver.click("Grouped")
            driver.assertShows("Mac Studio (Office)")
            driver.click("Decision history")
            assertEquals(GoatRouteName.SettingsDecisionInbox, activity.navigationState.stack.lastOrNull()?.route?.name)
            activity.onBackPressedDispatcher.onBackPressed()
            driver.settle()
            activity.onBackPressedDispatcher.onBackPressed()
            driver.settle()

            // P1-2: Library Memory icon-only Refresh action and flat memory rows.
            driver.click("Library")
            driver.click("Memory")
            driver.assertShows("4 memory files")
            driver.assertShows("Refresh memory")
            assertTrue(
                "Memory status bar Refresh button should be icon-only without a 'Refresh' text label",
                allLabels().none { it == "Refresh" },
            )
            driver.assertShows("people")
            driver.assertShows("projects")
            driver.assertShows("read-error.md")
            driver.click("people")
            driver.assertShows("All memory · people")
        } finally {
            controller.pause().stop().destroy()
            removeWindows()
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allLabels(): List<String> = driver.rootViews().flatMap(::composeRoots).flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true).flatMap { node ->
            driver.labelsOf(node)
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun requireBounds(label: String): Rect {
        val match = driver.rootViews().flatMap(::composeRoots).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstOrNull { node ->
            val labels = driver.labelsOf(node)
            val editable = node.config.getOrNull(SemanticsProperties.EditableText)?.text
            labels.any { it == label || it.contains(label) } || editable == label
        }
        assertNotNull("Expected node with label '$label' on screen", match)
        return match!!.boundsInWindow
    }
}
