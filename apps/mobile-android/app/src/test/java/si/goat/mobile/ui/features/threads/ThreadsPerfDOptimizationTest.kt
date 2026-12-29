package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ThreadsPerfDOptimizationTest {
    @Test
    fun priorityHoldTrackerPreservesHoldReleaseReEntryAndRollback() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val workspaceFlow = MutableStateFlow(base.workspace.value)
        val metaFlow = MutableStateFlow(base.threadsListMetadata.value)
        var failMarkRead = false
        val client = object : GoatCoreClient by base, ThreadsListClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = workspaceFlow
            override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metaFlow
            override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long): CoreActionResult {
                if (failMarkRead) return CoreActionResult.Rejected("offline")
                val updated = metaFlow.value.toMutableMap()
                for (id in threadIds) {
                    val cur = updated[id] ?: ThreadListItemMetadata(id, "host-mac-lan")
                    updated[id] = cur.copy(hasUnseenCompletion = false)
                }
                metaFlow.value = updated
                workspaceFlow.value = workspaceFlow.value.copy(
                    threads = workspaceFlow.value.threads.map {
                        if (it.id in threadIds) it.copy(unreadCount = 0) else it
                    },
                )
                return CoreActionResult.Accepted
            }
        }

        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        // thread-fleet-sync starts unread in Priority.
        assertTrue(
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Reading thread-fleet-sync on the server keeps it held in Priority until Clear Read.
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to (metaFlow.value["thread-fleet-sync"] ?: ThreadListItemMetadata("thread-fleet-sync", "host-cloud-pen"))
                .copy(hasUnseenCompletion = false)
        )
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 0) else it
            },
        )
        assertTrue(
            "Read thread must remain held in Priority until explicitly cleared",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Clear read releases the held thread out of Priority.
        vm.clearReadPriority()
        assertFalse(
            "Clear read must release held thread out of Priority",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().singleOrNull()?.rowThreadIds.orEmpty(),
        )

        // Re-entry: thread becomes unread again, then read -> must be held AGAIN (old release consumed).
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 1) else it
            },
        )
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = true)
        )
        assertTrue(
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = false)
        )
        workspaceFlow.value = workspaceFlow.value.copy(
            threads = workspaceFlow.value.threads.map {
                if (it.id == "thread-fleet-sync") it.copy(unreadCount = 0) else it
            },
        )
        assertTrue(
            "Re-entered thread must be held again after earlier release was consumed",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )

        // Failed markAllPriorityRead rolls back release and surfaces feedback message.
        metaFlow.value = metaFlow.value + (
            "thread-fleet-sync" to metaFlow.value["thread-fleet-sync"]!!.copy(hasUnseenCompletion = true)
        )
        failMarkRead = true
        vm.markAllPriorityRead()
        assertEquals("offline", vm.uiState.value.feedbackMessage)
        assertTrue(
            "Failed markThreadsRead must keep thread in Priority",
            "thread-fleet-sync" in vm.uiState.value.listItems
                .filterIsInstance<ThreadListV2Entry.PriorityHeader>().single().rowThreadIds,
        )
    }

    @Test
    fun thousandThreadPartitionPreservesLinearChildFoldAndCycleSafety() {
        val threads = buildThousandThreadsFixture()
        val meta = buildMap<String, ThreadListItemMetadata> {
            // Attach 100 parents x 4 children = 400 folded children, plus a 200-deep chain with back-edge cycle.
            for (p in 0 until 100) {
                val parentId = "t-parent-$p"
                put(parentId, ThreadListItemMetadata(parentId, "host-mac-lan"))
                for (c in 0 until 4) {
                    val childId = "t-child-$p-$c"
                    put(
                        childId,
                        ThreadListItemMetadata(
                            threadId = childId,
                            environmentId = "host-mac-lan",
                            launchedByThreadId = parentId,
                            status = if (p == 0 && c == 0) ThreadListStatus.APPROVAL else ThreadListStatus.READY,
                        ),
                    )
                }
            }
            // 200-deep chain with cycle back-edge chain-0 -> chain-199
            put(
                "t-chain-0",
                ThreadListItemMetadata("t-chain-0", "host-mac-lan", launchedByThreadId = "t-chain-199"),
            )
            for (k in 1 until 200) {
                put(
                    "t-chain-$k",
                    ThreadListItemMetadata("t-chain-$k", "host-mac-lan", launchedByThreadId = "t-chain-${k - 1}"),
                )
            }
        }

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                nowEpochMs = 1_700_001_000_000L,
            ),
        )

        // Parent 0 must lift child 0's APPROVAL status into Priority!
        val priorityHeader = result.entries.filterIsInstance<ThreadListV2Entry.PriorityHeader>().single()
        assertTrue("t-parent-0" in priorityHeader.rowThreadIds)
        // Folded children are hidden until launch group expands; launch groups exist for all 100 parents.
        val launchGroups = result.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>()
        assertTrue(launchGroups.size >= 100)
        assertFalse(result.visibleThreads.any { it.id.startsWith("t-child-") })
        // Cycle back-edge on chain must NOT hide the chain root!
        assertTrue(
            "Cyclic launch chain must keep a visible root",
            result.visibleThreads.any { it.id.startsWith("t-chain-") },
        )
    }

    private fun buildThousandThreadsFixture(): List<ThreadSummary> = buildList(1_000) {
        for (p in 0 until 100) {
            add(
                ThreadSummary(
                    id = "t-parent-$p",
                    title = "Parent thread $p",
                    projectName = "goat",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "${p + 1}m",
                    environmentId = "host-mac-lan",
                    updatedEpochMs = 1_700_000_900_000L - p * 1_000L,
                ),
            )
            for (c in 0 until 4) {
                add(
                    ThreadSummary(
                        id = "t-child-$p-$c",
                        title = "Child thread $p-$c",
                        projectName = "goat",
                        environmentName = "Mac Studio (Office)",
                        updatedRelativeLabel = "${p + 1}m",
                        environmentId = "host-mac-lan",
                        updatedEpochMs = 1_700_000_800_000L - (p * 4 + c) * 1_000L,
                    ),
                )
            }
        }
        for (k in 0 until 200) {
            add(
                ThreadSummary(
                    id = "t-chain-$k",
                    title = "Chain thread $k",
                    projectName = "goat",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "1h",
                    environmentId = "host-mac-lan",
                    updatedEpochMs = 1_700_000_500_000L - k * 1_000L,
                ),
            )
        }
        for (r in 0 until 300) {
            add(
                ThreadSummary(
                    id = "t-rest-$r",
                    title = "Active thread $r",
                    projectName = if (r % 2 == 0) "goat" else "goat-docs",
                    environmentName = if (r % 3 == 0) "cc-03 (Linux Builder)" else "Mac Studio (Office)",
                    updatedRelativeLabel = "${r + 1}m",
                    environmentId = if (r % 3 == 0) "host-cc03-ts" else "host-mac-lan",
                    updatedEpochMs = 1_700_000_200_000L - r * 1_000L,
                ),
            )
        }
    }
}
