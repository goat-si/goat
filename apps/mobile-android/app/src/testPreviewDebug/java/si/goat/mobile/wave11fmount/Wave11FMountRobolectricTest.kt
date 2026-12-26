package si.goat.mobile.wave11fmount

import android.content.Intent
import android.view.View
import androidx.test.core.app.ApplicationProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.assertSame
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.time.Duration
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.contactsheet.ComposeWindowDriver
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FShowcase
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.preview.liveview.PreviewVoiceTranscriber

/**
 * N5-201: every Wave 11F surface is reachable from a thread in the running app (debug demo launch, Preview client):
 * the thread's one status pill above the composer (computer use with its Emergency stop, the browser tabs and preview
 * devices, owner 2026-12-26) and its sheet, the floating browser card, Find in thread and Board in Thread actions,
 * dictation in the composer, and the two preview routes. A client with no host source shows none of them.
 */
@RunWith(RobolectricTestRunner::class)
// SDK 35 with native graphics: its own Robolectric sandbox in this task (Compose binds its main dispatcher to the
// first Choreographer per sandbox; the other SDK 35 native-graphics classes run in the forked contact sheet task).
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Wave11FMountRobolectricTest {
    private val driver = ComposeWindowDriver()
    private val ui = object {
        fun settle() { ShadowTrace.reset(); driver.settle(); ShadowTrace.reset() }
        fun click(label: String) { ShadowTrace.reset(); driver.click(label); ShadowTrace.reset() }
        fun assertShows(label: String) { ShadowTrace.reset(); driver.assertShows(label); ShadowTrace.reset() }
        fun dismissTopmost() { ShadowTrace.reset(); driver.dismissTopmost(); ShadowTrace.reset() }
        fun rootViews() = driver.rootViews()
    }

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @After
    fun closeWindows() {
        removeWindows()
        Wave11FShowcase.dictation = false
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    /** One test method: Compose's main dispatcher keeps the first test's Choreographer (A1 devlog). */
    @Test
    fun everyWave11FSurfaceIsReachableFromTheDemoThread() {
        assertSame("no host source, no surface", Wave11FServices.None, wave11fServicesFor(UnboundGoatCoreClient()))
        Wave11FShowcase.dictation = false
        // An open Material DropdownMenu polls its position every frame; with Robolectric's default unpaused
        // Choreographer each frame schedules the next at once, so looper.idle() never returns until the heap runs out
        // and the window recomposer dies (as DemoContactSheetTest notes). Paused, frames advance only in settle().
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))

        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        ui.settle()
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")

        // The status pill above the composer: its one-tap Stop, whatever the title names ("Computer use active" or
        // "Controlling {target}", MobileAutomationStrip.tsx:217-218).
        ui.assertShows("Emergency stop")
        // Floating browser card over the feed (RN ThreadBrowserFloat.tsx:118).
        ui.assertShows("Open live view")
        // The same pill counts the browser tabs and preview devices (RN floating-working-control.tsx:237-241).
        ui.assertShows("2 tabs open")
        ui.assertShows("1 device")
        // N13-201: RN Android has no transcriber (native/voiceTranscription.ts:3-12) and its interactive preview demo
        // offers no dictation, so the demo thread shows none.
        assertTrue("the interactive demo offers no dictation", findDescription { it == "Start dictation" } == null)
        // The showcase harness switch turns it on (RN showcase capture, VoiceInputProvider.tsx:51-56): dictation in the
        // composer (RN ComposerDictationControl.tsx:451) once the thread opens again.
        Wave11FShowcase.dictation = true
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        // N16-101: hit the chevron itself, immediately before the independent Stop action.
        driver.tapOffsetFrom("Stop", dxDp = -24f, dyDp = 16f)
        ui.assertShows("Expand user input")
        ui.click("Expand user input, 1 question")
        ui.click("Dismiss without answering")
        ui.assertShows("Start dictation")

        // Thread actions menu (RN ThreadHeader.tsx:55-76,105-120).
        ui.click("Thread actions")
        ui.assertShows("Find in thread")
        ui.click("Find in thread")
        ui.assertShows("Close find")
        ui.click("Close find")

        ui.click("Thread actions")
        ui.click("Board")
        ui.assertShows("Quick steer")
        ui.assertShows("Manage live work")
        ui.dismissTopmost()

        // The two preview routes (RN Stack.tsx:905-924), from the pill's sheet.
        driver.clickContaining("2 tabs open")
        driver.clickContaining("Open the device preview")
        ui.assertShows("Device options")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        driver.clickContaining("2 tabs open")
        driver.clickContaining("Tab 1")
        ui.assertShows("Close browser")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Thread actions")

        // Dictation outlives the thread screen (RN App.tsx:474-518 GlobalVoiceInputControl, ThreadComposer.tsx:385-398):
        // leaving the thread while recording shows the app-root edge pill, and finishing after returning commits the
        // transcript into the same draft instead of failing as stale.
        ui.click("Start dictation")
        ui.assertShows("Finish dictation")
        assertTrue("the focused thread owns dictation, so no pill", findDescription { it.contains("dictating into") } == null)
        // A form sheet over the thread unfocuses it like RN useIsFocused, so the app-root pill shows over the sheet
        // (RN App.tsx:479 mounts the control above every screen).
        ui.click("Open git controls")
        ui.assertShows("dictating into M3-B Android 4-screen interactive MVP")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Finish dictation")
        assertTrue("back on the thread, the pill hides again", findDescription { it.contains("dictating into") } == null)
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("dictating into M3-B Android 4-screen interactive MVP")
        // RN EdgeDictationPill.tsx:68-71 on Android: max(inset, 16) + 16 + fabSize(56) + 12 above the window bottom.
        val decor = controller.get().window.decorView
        val density = decor.resources.displayMetrics.density
        val navInset = androidx.core.view.ViewCompat.getRootWindowInsets(decor)
            ?.getInsets(androidx.core.view.WindowInsetsCompat.Type.navigationBars())?.bottom ?: 0
        val rnFloorOffset = maxOf(navInset / density, 16f) + 16f + 56f + 12f
        val pill = requireNotNull(findDescription { it.contains("dictating into") })
        val pillBottomOffsetDp = (decor.height - pill.bottom) / density
        // While the floating phone dock shows (navigator.stack.isEmpty()), WorkspaceShellRules.dictationPillFloor
        // lifts the pill 12dp above the dock so it clears the composer row instead of sitting over it at RN's
        // 56dp-FAB floor (100dp).
        assertTrue(
            "edge pill bottom offset ($pillBottomOffsetDp dp) must clear the RN floor ($rnFloorOffset dp) and dock",
            pillBottomOffsetDp >= rnFloorOffset - 1f && pillBottomOffsetDp <= 160f,
        )
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        ui.click("Finish dictation")
        ui.settle()
        assertTrue(
            "the transcript lands in the thread's draft",
            editableTexts().any { it.contains(PreviewVoiceTranscriber.DEMO_TRANSCRIPT) },
        )

        controller.pause().stop().destroy()
        removeWindows()
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    /** Text in every text field on screen (the driver finds fields by label, and a filled composer has none). */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun editableTexts(): List<String> = ui.rootViews().flatMap(::composeRoots).flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            .mapNotNull { it.config.getOrNull(SemanticsProperties.EditableText)?.text }
    }

    /** Window bounds of the first node whose content description matches, or null when none is on screen. */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun findDescription(matches: (String) -> Boolean): androidx.compose.ui.geometry.Rect? =
        ui.rootViews().flatMap(::composeRoots).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }.firstOrNull { node -> node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any(matches) }
            ?.boundsInWindow
}
