package si.goat.mobile.features.newtask

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.branchSearchQuery

/** Review finding 9: the Branch picker searches on the host and pages (NewTaskContextPickerScreens.tsx:377-385, 477-484). */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskBranchSearchTest {
    private val store = NewTaskFlowStore()
    private val ref = NewTaskProjectRef("host-mac-lan", "goat")

    private class PagingClient(base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val calls = mutableListOf<Pair<String, String?>>()
        val held = HashMap<String, CompletableDeferred<Unit>>()

        override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?): CoreValueResult<NewTaskBranchPage> {
            calls += query to cursor
            held[query]?.await()
            val all = (1..5).map { NewTaskBranch("$query-$it") }
            return when (cursor) {
                null -> CoreValueResult.Success(NewTaskBranchPage(all.take(2), nextCursor = "2"))
                "2" -> CoreValueResult.Success(NewTaskBranchPage(all.subList(2, 4), nextCursor = "4"))
                else -> CoreValueResult.Success(NewTaskBranchPage(all.drop(4), nextCursor = null))
            }
        }
    }

    @Test
    fun aSearchAsksTheHostAndLoadMoreFollowsTheCursorToTheEnd() = runTest(UnconfinedTestDispatcher()) {
        val client = PagingClient()
        val controller = NewTaskDraftController(client, store, this)
        controller.searchBranches("r1", ref, "feat")
        assertEquals(listOf("feat-1", "feat-2"), store.get("r1").branchSearch?.branches?.map { it.name })
        controller.loadMoreBranches("r1", ref)
        controller.loadMoreBranches("r1", ref)
        controller.loadMoreBranches("r1", ref)
        assertEquals((1..5).map { "feat-$it" }, store.get("r1").branchSearch?.branches?.map { it.name })
        assertNull(store.get("r1").branchSearch?.nextCursor)
        assertEquals(listOf("feat" to null, "feat" to "2", "feat" to "4"), client.calls)
    }

    @Test
    fun anAnswerForAnOlderQueryIsDropped() = runTest(UnconfinedTestDispatcher()) {
        val client = PagingClient().apply { held["fe"] = CompletableDeferred() }
        val controller = NewTaskDraftController(client, store, this)
        controller.searchBranches("r1", ref, "fe")
        controller.searchBranches("r1", ref, "fix")
        client.held.getValue("fe").complete(Unit)
        assertEquals("fix", store.get("r1").branchSearch?.query)
        assertEquals(listOf("fix-1", "fix-2"), store.get("r1").branchSearch?.branches?.map { it.name })
    }

    /**
     * The host counts pages from the start of a list that is sorted by the newest commit. A commit on another branch between two
     * pages moves the last branch of page one onto page two, and the picker's list ends the app when one key is there twice.
     */
    @Test
    fun aBranchThatMovedToTheNextPageIsListedOnce() = runTest(UnconfinedTestDispatcher()) {
        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) =
                CoreValueResult.Success(
                    if (cursor == null) {
                        NewTaskBranchPage(listOf(NewTaskBranch("main"), NewTaskBranch("a"), NewTaskBranch("a", isRemote = true)), nextCursor = "3")
                    } else {
                        NewTaskBranchPage(listOf(NewTaskBranch("a", isRemote = true), NewTaskBranch("b")), nextCursor = null)
                    },
                )
        }
        val controller = NewTaskDraftController(client, store, this)
        controller.searchBranches("r1", ref, "")
        controller.loadMoreBranches("r1", ref)
        assertEquals(
            listOf("main" to false, "a" to false, "a" to true, "b" to false),
            store.get("r1").branchSearch?.branches?.map { it.name to it.isRemote },
        )
    }

    @Test
    fun theQueryIsSanitizedLikeANewRefName() {
        assertEquals("my-branch", branchSearchQuery("  my branch "))
    }
}
