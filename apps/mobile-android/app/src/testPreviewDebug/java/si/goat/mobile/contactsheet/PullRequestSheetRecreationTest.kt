package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.sheets.PullRequestEditScreen
import si.goat.mobile.features.pullrequests.sheets.PullRequestInlineCommentArgs
import si.goat.mobile.features.pullrequests.sheets.PullRequestInlineCommentScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Text typed in the edit and inline comment sheets survives activity recreation (review fix-check). The app keeps
 * the client (MainActivity, DemoLaunchDebugTest) and the stack entry's ViewModelStore (GoatShellViewModel); this
 * test rebuilds the activity and the composition around the same two and checks the unsaved text is still there.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestSheetRecreationTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @After
    fun closeWindows() {
        removeWindows()
    }

    private fun host(entry: ViewModelStoreOwner, content: @Composable () -> Unit): ActivityController<ComponentActivity> {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            CompositionLocalProvider(LocalViewModelStoreOwner provides entry, LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = false) { content() }
            }
        }
        ui.settle()
        return controller
    }

    private fun recreate(controller: ActivityController<ComponentActivity>) {
        controller.pause().stop().destroy()
        removeWindows()
        ui.settle()
    }

    @Test
    fun unsavedTextInTheEditAndInlineCommentSheetsSurvivesRecreation() {
        val client = PreviewGoatCoreClient()
        val drafts = PullRequestReviewDraftStore()
        val editEntry = object : ViewModelStoreOwner {
            override val viewModelStore = ViewModelStore()
        }
        val edit: @Composable () -> Unit = { PullRequestEditScreen(client, target, PullRequestEditField.TITLE, null) }
        var controller = host(editEntry, edit)
        ui.assertShows("Save")
        ui.typeInto("Pull request title", "Typed before rotation")
        recreate(controller)
        controller = host(editEntry, edit)
        ui.assertShows("Save")
        assertEquals("Typed before rotation", ui.editableText("Pull request title"))
        recreate(controller)

        val inlineEntry = object : ViewModelStoreOwner {
            override val viewModelStore = ViewModelStore()
        }
        val args = PullRequestInlineCommentArgs(
            target = target,
            path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
            oldPath = null,
            position = PullRequestReviewPosition.Added(12),
            headSha = "a66bf5f200006537",
            code = "val tokens = tokenize(new)",
            draftId = null,
        )
        val inline: @Composable () -> Unit = { PullRequestInlineCommentScreen(client, drafts, args) }
        controller = host(inlineEntry, inline)
        ui.assertShows("Save draft")
        ui.typeInto("Inline review comment", "Guard whitespace-only text")
        recreate(controller)
        controller = host(inlineEntry, inline)
        ui.assertShows("Save draft")
        assertEquals("Guard whitespace-only text", ui.editableText("Inline review comment"))
        recreate(controller)
    }
}
