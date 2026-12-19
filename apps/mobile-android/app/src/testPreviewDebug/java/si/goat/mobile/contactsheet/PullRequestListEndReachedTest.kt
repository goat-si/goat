package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestListInput
import si.goat.mobile.features.pullrequests.data.PullRequestListResult
import si.goat.mobile.features.pullrequests.data.PullRequestListState
import si.goat.mobile.features.pullrequests.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.pullrequests.list.PullRequestsScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * N7-306: reaching the end of the pull request list loads the next page by itself (RN PullRequestsScreen.tsx:258-259,
 * onEndReached with a half-screen threshold), with no tap on Load more.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PullRequestListEndReachedTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun theNextPageLoadsWhenTheListEndIsReached() {
        val base = PreviewGoatCoreClient()
        val all = runBlocking {
            (base.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.OPEN)) as CoreValueResult.Success).value
        }
        val first = all.entries.first()
        val second = all.entries[1]
        val paged = object : GoatCoreClient by base {
            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                val result = base.listPullRequests(environmentId, input)
                if (result !is CoreValueResult.Success || result.value.entries.isEmpty()) return result
                return CoreValueResult.Success(
                    if (input.cursors.isNullOrEmpty()) {
                        result.value.copy(entries = listOf(first), truncated = true, nextCursors = mapOf(first.projectId to "page-2"))
                    } else {
                        result.value.copy(entries = result.value.entries.drop(1), truncated = false, nextCursors = emptyMap())
                    },
                )
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    PullRequestsScreen(coreClient = paged, preferencesStore = InMemoryPullRequestListPreferencesStore(), pushed = true)
                }
            }
        }
        ui.settle()
        ui.assertShows(first.title)
        ui.assertShows(second.title)
        controller.pause().stop().destroy()
    }
}
