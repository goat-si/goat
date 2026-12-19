package si.goat.mobile.features.pullrequests

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestRefreshSignals
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateInput
import si.goat.mobile.features.pullrequests.detail.PullRequestDetailViewModel
import si.goat.mobile.features.pullrequests.ui.PullRequestRetainedHolders
import si.goat.mobile.features.pullrequests.ui.retainedKey
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/** Fix-check finding: a retained holder must never outlive the client it talks to. */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestRetainedClientTest {
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val scopes = mutableListOf<CoroutineScope>()

    @Before
    fun mainDispatcher() {
        Dispatchers.setMain(StandardTestDispatcher())
    }

    @After
    fun cleanUp() {
        scopes.forEach { it.cancel() }
        Dispatchers.resetMain()
    }

    @Test
    fun theKeyFollowsTheClientIdentityAndTheInputs() {
        val first = PreviewGoatCoreClient()
        val second = PreviewGoatCoreClient()
        assertEquals(retainedKey("Detail", first, target), retainedKey("Detail", first, target))
        assertNotEquals(retainedKey("Detail", first, target), retainedKey("Detail", second, target))
        assertNotEquals(retainedKey("Detail", first, target), retainedKey("Detail", first, target.copy(number = 812)))
    }

    @Test
    fun aRecreatedClientGetsItsOwnHolderThatSeesWritesMadeThroughIt() = runTest {
        val store = ViewModelStore()
        val owner = object : ViewModelStoreOwner {
            override val viewModelStore: ViewModelStore = store
        }
        val holders = ViewModelProvider(owner)[PullRequestRetainedHolders::class.java]
        fun detailFor(client: PreviewGoatCoreClient): PullRequestDetailViewModel =
            holders.getOrPut(retainedKey("PullRequestDetailViewModel", client, target)) {
                val scope = CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { scopes += it }
                PullRequestDetailViewModel(target, client, ThreadDraftStore(), scope, StandardTestDispatcher(testScheduler))
            }

        val before = PreviewGoatCoreClient()
        val beforeDetail = detailFor(before)
        assertSame(beforeDetail, detailFor(before))

        // The demo launch builds a new client when the activity is recreated; an edit sheet then writes through it.
        val after = PreviewGoatCoreClient()
        val afterDetail = detailFor(after)
        assertNotSame(beforeDetail, afterDetail)
        advanceUntilIdle()
        after.updatePullRequest(PullRequestUpdateInput(target.ref, title = "Renamed after recreation"))
        PullRequestRefreshSignals.changed(target)
        advanceUntilIdle()

        assertEquals("Renamed after recreation", afterDetail.state.value.detail?.title)
    }
}
