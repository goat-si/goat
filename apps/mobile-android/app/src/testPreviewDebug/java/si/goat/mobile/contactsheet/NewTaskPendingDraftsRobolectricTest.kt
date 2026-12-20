package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder

/**
 * Pass 6 N7-204 in the running app: a saved draft (left with Back, or restored after the process died) is listed in
 * Threads; tapping it reopens it with its text, and Discard asks first (RN usePendingTaskListActions.ts:21-39).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskPendingDraftsRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun aSavedDraftIsListedReopenedAndDiscarded() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        val store = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store
        store.update("saved-1") { it.copy(project = NewTaskProjectRef("host-mac-lan", "goat"), text = "Fix the relay backoff\nthen measure it") }
        ui.click("Threads")
        // RN deriveUnsentThreadTitle: whitespace folds into one line.
        val title = "Fix the relay backoff then measure it"
        ui.assertShows(title)
        ui.click(title)
        ui.assertShows("What should we build")
        assertEquals("Fix the relay backoff\nthen measure it", ui.editableText())
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.click("Discard draft, $title")
        ui.assertShows("Discard draft?")
        ui.click("Cancel")
        assertEquals(1, store.pendingDrafts().size)
        ui.click("Discard draft, $title")
        ui.click("Discard")
        assertTrue(store.pendingDrafts().isEmpty())
        assertEquals(null, store.all.value["saved-1"])
        controller.pause().stop().destroy()
    }
}
