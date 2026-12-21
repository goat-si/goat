package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.list.LaunchPageSnapshot
import si.goat.mobile.features.threads.list.LaunchPageSourceSnapshot
import si.goat.mobile.features.threads.list.SCRATCH_PROJECT_KEY
import si.goat.mobile.features.threads.list.THREAD_LIST_V2_LAUNCH_PAGE
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.buildThreadProjectOptions
import si.goat.mobile.features.threads.list.canonicalRepositoryIdentity
import si.goat.mobile.features.threads.list.formatVisibleElapsedDuration
import si.goat.mobile.features.threads.list.launchPagesByRowKey
import si.goat.mobile.features.threads.list.opensWithLaunchRead
import si.goat.mobile.features.threads.list.resolveLauncherChildCounts
import si.goat.mobile.features.threads.list.resolveVisibleActiveTickKeys
import si.goat.mobile.features.threads.list.shouldRunVisibleTickClock
import si.goat.mobile.features.threads.list.stripManagedBareRepoSuffix
import si.goat.mobile.features.threads.list.threadMatchesProject
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16ThreadsListPerfTest {

    private val testDispatcher = UnconfinedTestDispatcher()

    // -------------------------------------------------------------------------
    // Part B — PR #6838: launch_pages/2 & Lazy 25-Row Child Paging + Real Unsent Count
    // -------------------------------------------------------------------------

    @Test
    fun b1_pr6838_launchPages2UnsentCountsAndLazy25RowChildPaging() = runTest(testDispatcher) {
        assertEquals(25, THREAD_LIST_V2_LAUNCH_PAGE)

        val pages = launchPagesByRowKey(
            listOf(
                LaunchPageSourceSnapshot(
                    environmentId = "env-1",
                    crossMachineLaunchSupported = true,
                    launches = listOf(
                        LaunchPageSnapshot(
                            parentThreadId = "parent-1",
                            remaining = 12,
                            totalCount = 40,
                            before = "cursor-1",
                        ),
                    ),
                ),
            ),
        )
        assertEquals(12, pages.unsent["env-1:parent-1"])
        assertEquals(40, pages.totals["env-1:parent-1"])
        assertEquals(true, pages.crossMachine["env-1:parent-1"])

        // Avoids double-counting SQLite/loaded rows against launch_pages/2 hostTotal.
        val resolved = resolveLauncherChildCounts(
            loadedCount = 25,
            sqliteTotal = 30,
            unsent = 12,
            hostTotal = 40,
            hostCrossMachine = true,
            unfoldedCount = 2,
        )
        assertEquals(30, resolved.localTotal)
        assertEquals(8, resolved.hostUnsent)
        assertEquals(38, resolved.totalCount)
        assertTrue(opensWithLaunchRead(loaded = 10, sqliteTotal = 12))
        assertFalse(opensWithLaunchRead(loaded = 25, sqliteTotal = 25))

        // launch_pages/1 (hostCrossMachine = false) preserves cross-machine loaded rows without clipping.
        val v1Resolved = resolveLauncherChildCounts(
            loadedCount = 10,
            sqliteTotal = 10,
            unsent = 5,
            hostTotal = 10,
            hostCrossMachine = false,
            sameMachineLoadedCount = 5,
        )
        assertEquals(5, v1Resolved.hostUnsent)
        assertEquals(15, v1Resolved.totalCount)

        // Lazy 25-row child slicing + real unsentDraftCount in both browse and search scopes.
        val parent = ThreadSummary("parent-1", "Orchestrator", "goat", "Mac Studio", "1m", environmentId = "env-1", updatedEpochMs = 10_000L)
        val children = (1..30).map { i ->
            ThreadSummary("child-$i", "Child $i", "goat", "Mac Studio", "1m", environmentId = "env-1", updatedEpochMs = 10_000L - i)
        }
        val meta = buildMap {
            put("parent-1", ThreadListItemMetadata("parent-1", "env-1"))
            children.forEach { c ->
                put(c.id, ThreadListItemMetadata(c.id, "env-1", launchedByThreadId = "parent-1"))
            }
        }
        val drafts = listOf(
            PendingThreadDraft("d1", "Draft 1", "env-1", projectName = "goat"),
            PendingThreadDraft("d2", "Draft 2", "env-1", projectName = "goat"),
        )
        val part = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent) + children,
                metadataByThreadId = meta,
                pendingDrafts = drafts,
                launchGroupsExpanded = mapOf("env-1:parent-1" to true),
                launchPages = pages,
            ),
        )
        val visibleChildren = part.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().filter { it.depth == 1 }
        assertEquals(25, visibleChildren.size)
        val moreRow = part.entries.filterIsInstance<ThreadListV2Entry.LaunchMoreRow>().single()
        assertEquals(15, moreRow.hidden) // 40 total (30 local + 10 host unsent) - 25 shown = 15
        assertEquals(2, part.unsentDraftCount)

        // P2 #11: Search scope also preserves real unsentDraftCount.
        val searchPart = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent),
                metadataByThreadId = meta,
                pendingDrafts = drafts,
                searchQuery = "Orchestrator",
            ),
        )
        assertEquals(2, searchPart.unsentDraftCount)

        val vm = ThreadsViewModel(
            coreClient = PreviewGoatCoreClient(),
            scope = backgroundScope,
            fleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
            computeDispatcher = testDispatcher,
            searchDebounceMs = 0L,
        )
        vm.showMoreLaunchChildren("env-1:parent-1")
        assertEquals(50, vm.launchGroupLimitForTest("env-1:parent-1"))
    }

    // -------------------------------------------------------------------------
    // Part B — PR #6936: Unified Bare-Repo & repositoryIdentity Grouping
    // -------------------------------------------------------------------------

    @Test
    fun b2_pr6936_unifiesBareReposWorktreesPreservesOrgsAndMapsHomeDirToScratch() {
        assertEquals("goat", stripManagedBareRepoSuffix("goat--daba010135ed.git"))
        assertEquals("goat", stripManagedBareRepoSuffix("goat--daba010135ed"))
        assertEquals(
            "goat",
            canonicalRepositoryIdentity(
                workspaceRoot = "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134",
                projectName = "goat-ae728596-ce65596bb7d54134",
            ),
        )
        assertEquals(
            "goat",
            canonicalRepositoryIdentity(
                workspaceRoot = "/Users/jun/Developer/goat",
                projectName = "goat",
            ),
        )
        // P2 #9: Different orgs with same repo name never collide.
        val orgA = canonicalRepositoryIdentity(null, "app", repositoryKey = "https://github.com/orgA/app.git")
        val orgB = canonicalRepositoryIdentity(null, "app", repositoryKey = "git@github.com:orgB/app.git")
        assertEquals("github.com/orga/app", orgA)
        assertEquals("github.com/orgb/app", orgB)
        assertNotEquals(orgA, orgB)

        // P2 #9: Home directory without an explicit project title maps to SCRATCH_PROJECT_KEY.
        assertEquals(
            SCRATCH_PROJECT_KEY,
            canonicalRepositoryIdentity(workspaceRoot = "/Users/jun", projectName = "jun"),
        )
        assertEquals(
            SCRATCH_PROJECT_KEY,
            canonicalRepositoryIdentity(workspaceRoot = "~", projectName = "~"),
        )

        val hosts = listOf(
            HostConnectionSummary("env-1", "Mac Studio", ConnectionRouteKind.DIRECT_LAN, "lan://1", isActive = true, isOnline = true),
            HostConnectionSummary("env-2", "MacBook Pro", ConnectionRouteKind.PEN_RELAY, "relay://2", isActive = false, isOnline = true),
        )
        val projects = listOf(
            PaletteProject("env-1", "p1", "goat", "/Users/jun/Developer/goat"),
            PaletteProject("env-1", "p2", "goat--daba010135ed.git", "/Users/jun/.goat2/repos/goat--daba010135ed.git"),
            PaletteProject("env-2", "p3", "goat-ae728596-ce65596bb7d54134", "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134"),
        )
        val worktreeThread = ThreadSummary(
            id = "t-wt",
            title = "Worktree lane",
            projectName = "goat-ae728596-ce65596bb7d54134",
            environmentName = "MacBook Pro",
            updatedRelativeLabel = "1m",
            environmentId = "env-2",
            workspaceRoot = "/Users/jun/.goat2/worktrees/goat--daba010135ed/goat-ae728596-ce65596bb7d54134",
            updatedEpochMs = 5_000L,
        )
        val mainThread = ThreadSummary(
            id = "t-main",
            title = "Main checkout",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "2m",
            environmentId = "env-1",
            workspaceRoot = "/Users/jun/Developer/goat",
            updatedEpochMs = 4_000L,
        )
        val options = buildThreadProjectOptions(projects, listOf(worktreeThread, mainThread), hosts, selectedMachineId = null)
        assertEquals(1, options.size)
        assertEquals("goat", options.single().key)
        assertEquals("goat", options.single().label)
        assertTrue(threadMatchesProject(worktreeThread, "goat"))
        assertTrue(threadMatchesProject(mainThread, "goat"))
    }

    // -------------------------------------------------------------------------
    // Part B — PR #6404: OPT-19 Saved-Group 25-Cap + Visible-Only Ticks
    // -------------------------------------------------------------------------

    @Test
    fun b3_pr6404_savedGroup25CapZeroLoadedMoreRowAndVisibleOnlyTicks() = runTest(testDispatcher) {
        val parent = ThreadSummary(
            id = "p-zero",
            title = "Launcher",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "1m",
            environmentId = "env-1",
            childrenTotal = 8,
            updatedEpochMs = 10_000L,
        )
        val meta = mapOf("p-zero" to ThreadListItemMetadata("p-zero", "env-1", launchUnsentCount = 8))
        val zeroLoaded = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent),
                metadataByThreadId = meta,
                launchGroupsExpanded = mapOf("env-1:p-zero" to true),
            ),
        )
        assertEquals(1, zeroLoaded.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().size)
        val more = zeroLoaded.entries.filterIsInstance<ThreadListV2Entry.LaunchMoreRow>().single()
        assertEquals(8, more.hidden)

        val vm = ThreadsViewModel(
            coreClient = PreviewGoatCoreClient(),
            scope = backgroundScope,
            fleetSelectionStore = FleetSelectionStore(InMemoryFleetKeyValueStore()),
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
            computeDispatcher = testDispatcher,
            searchDebounceMs = 0L,
        )
        vm.showMoreLaunchChildren("env-1:p-zero")
        assertEquals(50, vm.launchGroupLimitForTest("env-1:p-zero"))
        vm.toggleLaunchGroup("env-1:p-zero", expanded = true)
        assertEquals(25, vm.launchGroupLimitForTest("env-1:p-zero"))

        val runningVisible = ThreadSummary(
            id = "t-run-vis",
            title = "Visible running",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "now",
            environmentId = "env-1",
            isRunning = true,
            activeRunStartedAtMs = 10_000L,
            updatedEpochMs = 15_000L,
        )
        val runningOffscreen = ThreadSummary(
            id = "t-run-off",
            title = "Offscreen running",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "now",
            environmentId = "env-1",
            isRunning = true,
            activeRunStartedAtMs = 10_000L,
            updatedEpochMs = 14_000L,
        )
        val idleVisible = ThreadSummary(
            id = "t-idle-vis",
            title = "Visible idle",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "5m",
            environmentId = "env-1",
            isRunning = false,
            updatedEpochMs = 12_000L,
        )
        val part = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(runningVisible, runningOffscreen, idleVisible)),
        )
        val visKey = "v2-thread:env-1:t-run-vis"
        val idleKey = "v2-thread:env-1:t-idle-vis"
        val offscreenTickKeys = resolveVisibleActiveTickKeys(setOf(idleKey), part.entries)
        assertTrue(offscreenTickKeys.isEmpty())
        assertFalse(shouldRunVisibleTickClock(offscreenTickKeys, isScrollInProgress = false))

        val activeTickKeys = resolveVisibleActiveTickKeys(setOf(visKey, idleKey), part.entries)
        assertEquals(setOf(visKey), activeTickKeys)
        assertTrue(shouldRunVisibleTickClock(activeTickKeys, isScrollInProgress = false))
        assertFalse(shouldRunVisibleTickClock(activeTickKeys, isScrollInProgress = true))
        assertEquals("1m 5s", formatVisibleElapsedDuration(startedAtMs = 10_000L, nowMs = 75_000L))
    }
}
