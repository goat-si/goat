package si.goat.mobile.contactsheet

import android.content.Intent
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity

/**
 * Beta .33 lane L1: the four tabs at the bottom of the running app stay whole and on the screen while the window turns, folds and
 * unfolds and the keyboard comes and goes. Phones hold still, but a split-screen window, a foldable and a tablet turn.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = PORTRAIT)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WorkspaceDockRotationRobolectricTest {
    private val ui = ComposeWindowDriver()
    private lateinit var controller: ActivityController<MainActivity>
    private val activity get() = controller.get()

    @After
    fun closeWindows() = removeWindowsExcept(null)

    /** One method, because Compose keeps the first test's Choreographer (see [WorkspaceNavigationRobolectricTest]). */
    @Test
    fun theTabsStayWhileTheWindowTurnsAndTheKeyboardComesAndGoes() {
        val broken = listOf(
            "turning on every tab" to ::turningOnEveryTab,
            "typing in the search, then turning" to ::typingInTheSearchThenTurning,
            "turning with the keyboard up" to ::turningWithTheKeyboardUp,
            "typing in a bot chat, turning, going back, turning" to ::typingInAChatThenTurningAndGoingBack,
            "unfolding with the keyboard up" to ::unfoldingWithTheKeyboardUp,
            "a new activity after typing" to ::aNewActivityAfterTyping,
            "a floating keyboard" to ::aFloatingKeyboardCoversNothing,
        ).mapNotNull { (name, scenario) ->
            runCatching {
                launch()
                scenario()
            }.exceptionOrNull()?.let { "$name: ${it.message ?: it}" }.also { close() }
        }
        assertEquals("", broken.joinToString("\n"))
    }

    private fun turningOnEveryTab() {
        for (tab in TABS) {
            tapTab(tab)
            for (size in listOf(LANDSCAPE, PORTRAIT, LANDSCAPE, PORTRAIT)) {
                turn(size)
                assertTabs("$tab at $size")
            }
        }
    }

    private fun typingInTheSearchThenTurning() {
        tapTab("Threads")
        ui.click("Search threads")
        keyboard(320)
        assertNoTabs("while typing")
        keyboard(0)
        assertTabs("after typing")
        turn(LANDSCAPE)
        assertTabs("landscape")
        turn(PORTRAIT)
        assertTabs("portrait")
    }

    private fun turningWithTheKeyboardUp() {
        tapTab("Threads")
        ui.click("Search threads")
        keyboard(320)
        turn(LANDSCAPE)
        keyboard(220)
        assertNoTabs("while typing in landscape")
        keyboard(0)
        assertTabs("landscape")
        turn(PORTRAIT)
        assertTabs("portrait")
    }

    private fun typingInAChatThenTurningAndGoingBack() {
        ui.click("Message GOAT")
        ui.assertShows("Send message")
        keyboard(320)
        turn(LANDSCAPE)
        keyboard(220)
        activity.onBackPressedDispatcher.onBackPressed()
        keyboard(0)
        assertTabs("back in landscape")
        turn(PORTRAIT)
        assertTabs("back in portrait")
        turn(LANDSCAPE)
        assertTabs("landscape again")
    }

    private fun unfoldingWithTheKeyboardUp() {
        tapTab("Threads")
        ui.click("Search threads")
        keyboard(320)
        turn(UNFOLDED)
        keyboard(0)
        turn(PORTRAIT)
        assertTabs("folded again")
        turn(UNFOLDED)
        turn(LANDSCAPE)
        assertTabs("landscape")
    }

    private fun aNewActivityAfterTyping() {
        tapTab("Threads")
        ui.click("Search threads")
        keyboard(320)
        val saved = Bundle()
        controller.pause().stop().saveInstanceState(saved).destroy()
        removeWindowsExcept(null)
        controller = Robolectric.buildActivity(MainActivity::class.java, demo()).setup(saved)
        ui.settle()
        assertTabs("in a new activity")
        turn(LANDSCAPE)
        assertTabs("landscape")
    }

    /** A floating keyboard is up and takes no room, so the tabs stay. The list must still scroll clear of them. */
    private fun aFloatingKeyboardCoversNothing() {
        tapTab("Threads")
        turn(LANDSCAPE)
        keyboard(0)
        val docked = lastRowAboveTabs()
        assertTrue("The last thread clears the tabs without a keyboard: $docked", docked >= 0f)
        dispatch(imeDp = 0, imeVisible = true)
        assertTabs("under a floating keyboard")
        val floating = lastRowAboveTabs()
        assertTrue("The last thread is ${-floating}dp behind the tabs", floating >= 0f)
    }

    // ---- the window ----

    private fun launch() {
        RuntimeEnvironment.setQualifiers(PORTRAIT)
        controller = Robolectric.buildActivity(MainActivity::class.java, demo()).setup()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        keyboard(0)
        assertTabs("at the start")
    }

    private fun demo() =
        Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)

    private fun close() {
        runCatching { controller.pause().stop().destroy() }
        removeWindowsExcept(null)
    }

    /** The app handles these changes itself, so the activity stays and its window gets the new size. */
    private fun turn(qualifiers: String) {
        val before = activity
        RuntimeEnvironment.setQualifiers("+$qualifiers")
        controller.configurationChange()
        val metrics = activity.resources.displayMetrics
        // Robolectric keeps the window's first size. Android resizes it and tells its views.
        activity.window.setLayout(metrics.widthPixels, metrics.heightPixels)
        activity.window.decorView.dispatchConfigurationChanged(activity.resources.configuration)
        ui.settle()
        assertTrue("The activity stays", before === activity)
        val decor = activity.window.decorView
        assertEquals("The window turned", metrics.widthPixels to metrics.heightPixels, decor.width to decor.height)
    }

    private fun keyboard(heightDp: Int) = dispatch(heightDp, imeVisible = heightDp > 0)

    private fun dispatch(imeDp: Int, imeVisible: Boolean) {
        val density = activity.resources.displayMetrics.density
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, (24 * density).toInt()))
            .setVisible(WindowInsetsCompat.Type.navigationBars(), true)
            .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, (imeDp * density).toInt()))
            .setVisible(WindowInsetsCompat.Type.ime(), imeVisible)
            .build()
        composeViews(activity.window.decorView).forEach { ViewCompat.dispatchApplyWindowInsets(it as View, insets) }
        ui.settle()
    }

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    private fun composeViews(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeViews(view.getChildAt(it)) }
        else -> emptyList()
    }

    // ---- what is on it ----

    @OptIn(ExperimentalComposeUiApi::class)
    private fun nodes(): List<SemanticsNode> = composeViews(activity.window.decorView).flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
    }

    /** The dock's tabs by name. Inbox also says how many wait. */
    private fun tabs(): Map<String, SemanticsNode> = TABS.mapNotNull { tab ->
        nodes().filter { node ->
            node.config.getOrNull(SemanticsActions.OnClick) != null && ui.labelsOf(node).any { it == tab || it.startsWith("$tab, ") }
        }.maxByOrNull { it.boundsInWindow.bottom }?.let { tab to it }
    }.toMap()

    private fun tapTab(tab: String) {
        tabs().getValue(tab).config[SemanticsActions.OnClick].action!!.invoke()
        ui.settle()
    }

    private fun assertTabs(moment: String) {
        val shown = tabs()
        assertEquals("The tabs $moment", TABS, shown.keys.toList())
        val density = activity.resources.displayMetrics.density
        val window = Rect(0f, 0f, activity.window.decorView.width.toFloat(), activity.window.decorView.height.toFloat())
        val tops = shown.values.map { it.boundsInWindow.top }
        assertEquals("The tabs share one row $moment", 1, tops.distinct().size)
        assertTrue("The tabs are at the bottom $moment", window.bottom - shown.values.first().boundsInWindow.bottom < 60 * density)
        shown.forEach { (tab, node) ->
            val visible = node.boundsInWindow
            assertEquals("$tab is cut off $moment", node.size.height.toFloat(), visible.height, 1f)
            assertEquals("$tab is cut off at the side $moment", node.size.width.toFloat(), visible.width, 1f)
            assertTrue("$tab is too small to tap $moment", visible.height >= 44 * density)
            assertTrue("$tab is outside the window $moment", visible.left >= 0f && visible.right <= window.right && visible.bottom <= window.bottom)
        }
    }

    private fun assertNoTabs(moment: String) = assertEquals("The tabs make room $moment", emptySet<String>(), tabs().keys)

    /** Scrolls the list to its end and answers how far its last row ends above the dock, in dp. */
    private fun lastRowAboveTabs(): Float {
        repeat(6) { ui.scrollVertically(4_000f) }
        val list = nodes().filter { it.config.getOrNull(SemanticsActions.ScrollBy) != null }
            .maxBy { it.size.height.toLong() * it.size.width }
        val lastBottom = list.children.maxOf { it.positionInWindow.y + it.size.height }
        val dockTop = nodes().filter { it.config.getOrNull(SemanticsActions.OnClick) != null && "New thread" in ui.labelsOf(it) }
            .maxOf { it.boundsInWindow.top }
        return (dockTop - lastBottom) / activity.resources.displayMetrics.density
    }

    private companion object {
        val TABS = listOf("Bots", "Threads", "Inbox", "Library")
    }
}

private const val PORTRAIT = "w411dp-h891dp-port-xhdpi"
private const val LANDSCAPE = "w891dp-h411dp-land-xhdpi"
private const val UNFOLDED = "w841dp-h700dp-land-xhdpi"
