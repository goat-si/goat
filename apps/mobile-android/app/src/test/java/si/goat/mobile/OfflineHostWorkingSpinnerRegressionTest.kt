package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.StatusWordBadge
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadMachineReachability
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.resolveThreadStatusWord
import si.goat.mobile.features.threads.list.resolveVisibleActiveTickKeys

/**
 * RED -> GREEN regression tests for #7768 follow-up #2:
 * Offline-host threads must not spin "Working" or run the 1 Hz elapsed tick clock.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class OfflineHostWorkingSpinnerRegressionTest {

    private fun workingThread(envId: String) = ThreadSummary(
        id = "thr-$envId",
        title = "Long build",
        projectName = "goat",
        environmentId = envId,
        environmentName = "Mac",
        updatedRelativeLabel = "2m",
        isRunning = true,
        activeRunStartedAtMs = 1_000_000L,
    )

    @Test
    fun offlineAndUnknownHostThreadsDoNotTickVisibleElapsedClock() {
        val offlineThread = workingThread("env-offline")
        val onlineThread = workingThread("env-online")
        val partition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(offlineThread, onlineThread),
                hostLabelsById = mapOf("env-offline" to "Offline Mac", "env-online" to "Online Studio"),
                hostCount = 2,
                onlineHostIds = setOf("env-online"),
                offlineHostIds = setOf("env-offline"),
                hasHostCatalog = true,
                nowEpochMs = 1_060_000L,
                workingShelfExpanded = true,
            ),
        )
        val rows = partition.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
        val offlineRow = rows.single { it.thread.id == "thr-env-offline" }
        val onlineRow = rows.single { it.thread.id == "thr-env-online" }
        assertEquals(ThreadMachineReachability.OFFLINE, offlineRow.machineReachability)
        assertEquals(ThreadMachineReachability.ONLINE, onlineRow.machineReachability)

        val ticking = resolveVisibleActiveTickKeys(setOf(offlineRow.key, onlineRow.key), partition.entries)
        assertFalse("Offline-host row must not tick", offlineRow.key in ticking)
        assertTrue("Online-host row must still tick", onlineRow.key in ticking)

        // Cold-start empty catalog fails closed (no ticking).
        val coldPartition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(offlineThread),
                hasHostCatalog = true,
                nowEpochMs = 1_060_000L,
                workingShelfExpanded = true,
            ),
        )
        val coldRow = coldPartition.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
        assertEquals(ThreadMachineReachability.CONNECTING_OR_UNKNOWN, coldRow.machineReachability)
        assertTrue(resolveVisibleActiveTickKeys(setOf(coldRow.key), coldPartition.entries).isEmpty())
    }

    @Test
    fun workingSpinnerRestsWhenHostIsOfflineOrConnecting() {
        val working = resolveThreadStatusWord(ThreadListStatus.WORKING)!!
        for (reachability in listOf(ThreadMachineReachability.OFFLINE, ThreadMachineReachability.CONNECTING_OR_UNKNOWN)) {
            val screen = Beta22TestScreen {
                GoatNativeTheme {
                    StatusWordBadge(
                        word = working,
                        durationLabel = "12s",
                        colors = GoatTheme.colors,
                        machineReachability = reachability,
                    )
                }
            }
            try {
                screen.settle()
                assertFalse("Spinner must not animate when reachability=$reachability", screen.isAnimating)
            } finally {
                screen.close()
            }
        }
    }
}
