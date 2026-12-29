package si.goat.mobile.ui.features.threads

import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.resolveThreadPrControl

class ThreadsListV2PartitionTest {

    private fun thread(
        id: String,
        title: String = "Thread $id",
        project: String = "goat",
        envId: String = "host-1",
        envName: String = "Mac Studio",
        updated: Long = 1_000L,
        unread: Int = 0,
        pinned: Boolean = false,
        archived: Boolean = false,
        needsAttention: Boolean = false,
        running: Boolean = false,
        prState: PullRequestBadgeState? = null,
        prNumber: Int? = null,
    ) = ThreadSummary(
        id = id,
        title = title,
        projectName = project,
        environmentName = envName,
        updatedRelativeLabel = "5m",
        unreadCount = unread,
        needsAttention = needsAttention,
        isRunning = running,
        pullRequestState = prState,
        pullRequestNumber = prNumber,
        environmentId = envId,
        isPinned = pinned,
        isArchived = archived,
        updatedEpochMs = updated,
    )

    @Test
    fun pageOneAlwaysRetainsNeedsYouAndRunningThreadsWithZeroDisjointLeakage() {
        val threads = listOf(
            thread("idle-newest", updated = 5_000),
            thread("idle-2", updated = 4_000),
            thread("idle-3", updated = 3_000),
            thread("old-needs-you", updated = 100),
            thread("old-running", updated = 50),
        )
        val meta = mapOf(
            "old-needs-you" to ThreadListItemMetadata("old-needs-you", "host-1", status = ThreadListStatus.INPUT),
            "old-running" to ThreadListItemMetadata("old-running", "host-1", status = ThreadListStatus.WORKING),
        )

        // R5-07: Page-1 limit of 2 chronological rows MUST still keep older needs-you and running threads.
        val pageOne = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pageOneLimit = 2,
            ),
        )
        val ids = pageOne.visibleThreads.map { it.id }
        assertTrue("Page 1 must retain needs-you thread", "old-needs-you" in ids)
        assertTrue("Page 1 must retain running thread", "old-running" in ids)
        assertTrue("Page 1 keeps newest idle rows", "idle-newest" in ids && "idle-2" in ids)
        assertFalse("Older idle row beyond page-1 cutoff is excluded", "idle-3" in ids)

        // Disjoint machine+project scope MUST return strictly empty (zero leakage).
        val disjoint = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = threads,
                metadataByThreadId = meta,
                pageOneLimit = 2,
                isDisjointScope = true,
            ),
        )
        assertTrue("Disjoint scope must never leak active rows", disjoint.entries.isEmpty())
    }

    @Test
    fun singlePullRequestRequiresRealProjectAndRepositoryIdentifiers() {
        val item = thread("t1", project = "Display name", prNumber = 42)
        assertNull(resolveThreadPrControl(item, null))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", projectId = "project")))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", prRepository = "owner/repo")))
    }
}
