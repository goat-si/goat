package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.sheets.PullRequestSheetContent
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * N7-307: while a review or edit is submitting, tapping the scrim or dragging the sheet away keeps it open, as Back
 * already did (RN PullRequestSheetContent.tsx:37-42, gestureEnabled = !busy); once idle the sheet dismisses again.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestBusySheetDismissTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun aBusySheetStaysOpenUntilTheSubmissionEnds() {
        var busy by mutableStateOf(true)
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequestEdit) {
                PullRequestSheetContent(title = "Edit title", subtitle = "#6537", onClose = {}, busy = busy) {
                    Text("Form body")
                }
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(PullRequestRoutes.edit(target, PullRequestEditField.TITLE))
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) { GoatNavigationHost(navigator) { } }
        }
        ui.settle()
        ui.assertShows("Form body")
        val key = navigator.stack.single().key
        assertTrue("busy blocks removal", navigator.removalBlocked(key))
        ui.click("Close sheet")
        assertEquals(listOf(GoatRouteName.PullRequestEdit), navigator.stack.map { it.route.name })

        busy = false
        ui.settle()
        ui.click("Close sheet")
        assertTrue(navigator.stack.isEmpty())
        controller.pause().stop().destroy()
    }
}
