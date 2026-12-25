package si.goat.mobile.core.persistence

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.launched.ExternalJobRef
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2PartitionResult
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.deriveLaunchPagesIndex

/** The thread list the person sees before a computer answers. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SavedFirstScreenTest {
    private val now = 1_770_000_000_000L

    /** Every text is Korean and as long as the file keeps it, so each takes three bytes a character. */
    private fun korean(length: Int, index: Int) = "$index " + "가".repeat(length)

    private fun workspace(threads: Int) = WorkspaceSnapshot(
        CoreConnectionState.Connected("env-0", "맥", "Pen"), "맥", "J", 0, emptyList(),
        List(threads) { index ->
            ThreadSummary(
                id = "env-$index::thr_0123456789abcdef0123456789abcdef", title = korean(120, index), projectName = korean(64, index),
                environmentName = korean(48, index), updatedRelativeLabel = "방금 전", unreadCount = 3, environmentId = "env-0123456789abcdef-$index",
                lastMessagePreview = korean(200, index), updatedEpochMs = now - index, childrenTotal = 1475, childrenRunning = 13, providerId = "codex",
            )
        },
        emptyList(), emptyList(),
        hosts = List(30) { HostConnectionSummary("env-$it", korean(48, it), ConnectionRouteKind.PEN_RELAY, korean(128, it), it == 0, isOnline = true, activeThreadCount = 9) },
    )

    private fun firstScreen(store: HotShellDiskSnapshotStore): ThreadListV2PartitionResult {
        val threads = store.loadSync()!!.toColdWorkspaceSnapshot(now)!!.threads
        return buildThreadListV2Partition(
            ThreadListV2Input(threads = threads, hostCount = 30, nowEpochMs = now, launchPages = deriveLaunchPagesIndex(threads, emptyMap())),
        )
    }

    @Test
    fun aSavedThreadStillKnowsItsExternalJob() {
        val saved = workspace(2).let { it.copy(threads = listOf(it.threads[0].copy(externalJob = ExternalJobRef("env-hub", "job")), it.threads[1])) }
        val json = HotShellDiskSnapshot.fromWorkspace(saved, now)!!.toJsonString()
        val threads = HotShellDiskSnapshot.fromJsonString(json)!!.toColdWorkspaceSnapshot(now)!!.threads
        assertEquals(listOf(ExternalJobRef("env-hub", "job"), null), threads.map { it.externalJob })
    }

    @Test
    fun theFirstScreenShowsTwoHundredThreadsWithTheirFullKoreanTextInLessThan200Milliseconds() {
        val file = File.createTempFile("first-screen", ".json")
        try {
            val store = HotShellDiskSnapshotStore(file) { now }
            assertTrue(store.saveFromWorkspaceSync(workspace(260)))
            assertTrue("The file has " + file.length() + " bytes", file.length() <= HotShellDiskSnapshot.MAX_BYTES)
            val rows = firstScreen(store).entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            assertEquals(200, rows.size)
            assertTrue("No preview was cut to make room", rows.all { it.thread.lastMessagePreview.length == 200 })
            assertEquals("The line of a coordinator is there too", 200, firstScreen(store).entries.count { it is ThreadListV2Entry.LaunchGroupRow })
            val took = List(7) { System.nanoTime().let { start -> firstScreen(store); (System.nanoTime() - start) / 1_000_000 } }.sorted()
            println("First screen from " + file.length() + " bytes took " + took + " ms")
            assertTrue("It took $took ms", took[3] < 200)
        } finally {
            file.delete()
        }
    }
}
