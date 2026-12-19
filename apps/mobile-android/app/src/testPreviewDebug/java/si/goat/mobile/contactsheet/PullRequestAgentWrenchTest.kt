package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.detail.PullRequestActionToolbar
import si.goat.mobile.features.pullrequests.detail.PullRequestDetailUiState
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * N7-308: the toolbar's wrench appears only when one of its agent actions can run. With only archived linked threads
 * and no new-thread destination every item would be disabled, so the wrench is hidden (RN PullRequestControls.tsx:107-216
 * always has "Start a new thread"; pullRequestAgentTasks.ts:29-37 disables archived threads for non-ask tasks).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestAgentWrenchTest {
    private val ui = ComposeWindowDriver()
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val wrench = "PR agent actions"

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun theWrenchHidesWhenNoAgentActionCanRun() {
        val client = PreviewGoatCoreClient()
        val base = runBlocking {
            PullRequestDetailUiState(
                target = target,
                environment = (client.loadPullRequestEnvironments() as CoreValueResult.Success).value.first { it.id == target.environmentId },
                detail = (client.loadPullRequestDetail(target.ref) as CoreValueResult.Success).value,
                isLoading = false,
                canStartNewThread = false,
            )
        }
        val archived = PullRequestLinkedThread("t-archived", "proj-goat", "Old review thread", archivedAt = "2026-12-18T00:00:00Z")
        val active = PullRequestLinkedThread("t-active", "proj-goat", "Review thread")
        var state by mutableStateOf(base.copy(linkedThreads = listOf(archived)))
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                PullRequestActionToolbar(
                    state = state,
                    pendingReviewCommentCount = 0,
                    canDrawReview = true,
                    canDrawThread = true,
                    onOpenReview = {},
                    onSelectAgentEvent = {},
                    onOpenFiles = {},
                )
            }
        }
        ui.settle()
        ui.assertShows("Changed files")
        assertFalse("archived only: no wrench", wrench in ui.describeClickables())

        state = base.copy(linkedThreads = listOf(active))
        ui.settle()
        assertTrue("active thread: wrench", wrench in ui.describeClickables())
        controller.pause().stop().destroy()
    }
}
