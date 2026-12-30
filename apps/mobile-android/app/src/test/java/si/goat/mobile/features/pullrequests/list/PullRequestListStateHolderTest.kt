package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDiffStat
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.list.InMemoryPullRequestListPreferencesStore
import si.goat.mobile.features.prs.list.PullRequestListStateHolder

/** Refresh, paging and a cursor that does not move on in [PullRequestListStateHolder]. */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestListStateHolderTest {
    @Test
    fun pullToRefreshCallsInvalidateThenReloadsAndQuickActionUpdatesEntry() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val base = previewClientWithOfflineMachine()
        val invalidatedEnvs = mutableListOf<String>()
        val spyClient = object : GoatCoreClient by base {
            override suspend fun invalidatePullRequests(
                environmentId: String,
                ref: PullRequestRef?,
            ): CoreValueResult<Unit> {
                invalidatedEnvs.add(environmentId)
                return base.invalidatePullRequests(environmentId, ref)
            }
        }
        val holder = PullRequestListStateHolder(spyClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
        holder.start()
        runCurrent()

        holder.refresh()
        runCurrent()
        assertEquals(listOf("host-mac-lan"), invalidatedEnvs)
        assertFalse(holder.uiState.value.refreshing)

        val target = holder.uiState.value.entries.first { it.entry.number == 6550 }
        holder.performStateAction(target, PullRequestAction.CLOSE)
        runCurrent()
        assertNull(holder.uiState.value.actionError)
        // Closed PR is filtered out of Open list immediately after patch + reload.
        assertTrue(holder.uiState.value.entries.none { it.entry.number == 6550 })
    }

    @Test
    fun paginatesWithCursorsDetectsStuckCursorAndHydratesZeroDiffStats() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val base = previewClientWithOfflineMachine()
        val page1 = (base.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.OPEN)) as CoreValueResult.Success).value
        val zeroStatEntry = page1.entries.first().copy(additions = 0, deletions = 0)
        var stuckCursor = true
        val pagedClient = object : GoatCoreClient by base {
            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> {
                return if (input.cursors.isNullOrEmpty()) {
                    CoreValueResult.Success(
                        page1.copy(
                            entries = listOf(zeroStatEntry),
                            truncated = true,
                            nextCursors = mapOf("proj-goat" to "cursor-1"),
                        ),
                    )
                } else {
                    CoreValueResult.Success(
                        page1.copy(
                            entries = page1.entries.drop(1),
                            truncated = stuckCursor,
                            nextCursors = if (stuckCursor) mapOf("proj-goat" to "cursor-1") else emptyMap(),
                        ),
                    )
                }
            }

            override suspend fun loadPullRequestListStats(
                environmentId: String,
                refs: List<PullRequestRef>,
            ): CoreValueResult<List<PullRequestDiffStat>> = CoreValueResult.Success(
                refs.map { PullRequestDiffStat(it.projectId, it.repository, it.number, 99, 12, it.host) },
            )
        }
        val holder = PullRequestListStateHolder(pagedClient, InMemoryPullRequestListPreferencesStore(), backgroundScope, dispatcher)
        holder.start()
        runCurrent()

        // Diff stats hydrated automatically for visible entry with 0 additions + 0 deletions.
        val hydrated = holder.uiState.value.entries.single().entry
        assertEquals(99, hydrated.additions)
        assertEquals(12, hydrated.deletions)
        assertTrue(holder.uiState.value.hasMore)

        // Stuck cursor surfaces retryable error.
        holder.loadMore()
        runCurrent()
        assertEquals("Couldn't advance the list. Try again.", holder.uiState.value.loadMoreError)

        // Retry with advancing cursor clears error and appends remaining entries.
        stuckCursor = false
        holder.loadMore(retry = true)
        runCurrent()
        assertNull(holder.uiState.value.loadMoreError)
        assertFalse(holder.uiState.value.hasMore)
        assertEquals(5, holder.uiState.value.entries.size)
    }
}
