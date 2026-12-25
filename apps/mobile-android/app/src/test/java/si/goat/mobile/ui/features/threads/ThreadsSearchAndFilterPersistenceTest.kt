package si.goat.mobile.ui.features.threads

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.list.ThreadsConnectionPill
import si.goat.mobile.features.threads.list.ThreadsConnectionPillKind
import si.goat.mobile.features.threads.list.ThreadsTabFilterState
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.countRunningTerminals
import si.goat.mobile.features.threads.list.resolveThreadsConnectionPill
import si.goat.mobile.features.threads.list.usesProjectSheet

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class ThreadsSearchAndFilterPersistenceTest {

    @Test
    fun openSearchResetsTerminalsAndClearKeepsSearchOpen() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val tabFilter = ThreadsTabFilterState()
        val vm = ThreadsViewModel(
            coreClient = client,
            scope = backgroundScope,
            tabFilterState = tabFilter,
        )

        vm.toggleTerminals()
        assertTrue(vm.uiState.value.terminalsSelected)
        assertFalse(vm.uiState.value.isSearchOpen)

        // RN ThreadsTabHeader.tsx:53 — opening search resets Terminals filter to all.
        vm.openSearch()
        assertTrue(vm.uiState.value.isSearchOpen)
        assertFalse(vm.uiState.value.terminalsSelected)

        vm.updateSearchQuery("backoff")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.single().id)

        vm.clearSearchQuery()
        assertEquals("", vm.uiState.value.searchQuery)
        assertTrue(vm.uiState.value.isSearchOpen)
        assertEquals(3, vm.uiState.value.flatThreads.size)

        vm.cancelSearch()
        assertFalse(vm.uiState.value.isSearchOpen)
        assertEquals("", vm.uiState.value.searchQuery)
    }

    @Test
    fun machineAndProjectPersistAcrossNewInstancesWhileTerminalsIsProcessScoped() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val storage = InMemoryFleetKeyValueStore()
            val processTabFilter = ThreadsTabFilterState()

            val firstVm = ThreadsViewModel(
                coreClient = client,
                scope = backgroundScope,
                fleetSelectionStore = FleetSelectionStore(storage),
                filterStore = ThreadsFilterStore(storage),
                tabFilterState = processTabFilter,
            )

            firstVm.selectMachine("host-mac-lan")
            firstVm.selectProject("goat")
            firstVm.toggleTerminals()

            assertEquals("host-mac-lan", firstVm.uiState.value.selectedMachineId)
            assertEquals("goat", firstVm.uiState.value.selectedProjectKey)
            assertTrue(firstVm.uiState.value.terminalsSelected)

            // Same process (tab switch / activity recreation): machine, project, and Terminals survive.
            val recreatedVm = ThreadsViewModel(
                coreClient = client,
                scope = backgroundScope,
                fleetSelectionStore = FleetSelectionStore(storage),
                filterStore = ThreadsFilterStore(storage),
                tabFilterState = processTabFilter,
            )
            assertEquals("host-mac-lan", recreatedVm.uiState.value.selectedMachineId)
            assertEquals("goat", recreatedVm.uiState.value.selectedProjectKey)
            assertTrue(recreatedVm.uiState.value.terminalsSelected)

            // New process: machine and project restore from device prefs, Terminals resets to all.
            val freshProcessVm = ThreadsViewModel(
                coreClient = client,
                scope = backgroundScope,
                fleetSelectionStore = FleetSelectionStore(storage),
                filterStore = ThreadsFilterStore(storage),
                tabFilterState = ThreadsTabFilterState(),
            )
            assertEquals("host-mac-lan", freshProcessVm.uiState.value.selectedMachineId)
            assertEquals("goat", freshProcessVm.uiState.value.selectedProjectKey)
            assertFalse(freshProcessVm.uiState.value.terminalsSelected)
            assertEquals(1, freshProcessVm.uiState.value.flatThreads.size)
            assertEquals("thread-m3b", freshProcessVm.uiState.value.flatThreads.single().id)
        }

    @Test
    fun sharedFleetStoreFlowUpdatesThreadsAndResetRespectsTerminalsMode() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val storage = InMemoryFleetKeyValueStore()
            val sharedFleetStore = FleetSelectionStore(storage)
            val filterStore = ThreadsFilterStore(storage)
            val vm = ThreadsViewModel(
                coreClient = client,
                scope = backgroundScope,
                fleetSelectionStore = sharedFleetStore,
                filterStore = filterStore,
            )

            sharedFleetStore.select("host-cc03-ts")
            assertEquals("host-cc03-ts", vm.uiState.value.selectedMachineId)
            assertEquals(1, vm.uiState.value.flatThreads.size)
            assertEquals("thread-pen-relay", vm.uiState.value.flatThreads.single().id)

            vm.selectProject("goat")
            vm.toggleTerminals()

            // RN ThreadListFilters.tsx:448-451: reset clears machine, keeps project while Terminals is on.
            vm.resetThreadFilters()
            assertNull(vm.uiState.value.selectedMachineId)
            assertEquals("goat", vm.uiState.value.selectedProjectKey)

            // Turning Terminals off reveals project filter; reset then clears project too.
            vm.toggleTerminals()
            assertFalse(vm.uiState.value.terminalsSelected)
            vm.resetThreadFilters()
            assertNull(vm.uiState.value.selectedProjectKey)
            assertNull(filterStore.selectedProjectKey)
        }

    @Test
    fun projectPickerUsesSheetOverEightProjectsAndTerminalsCountIsHonest() =
        runTest(UnconfinedTestDispatcher()) {
            val preview = PreviewGoatCoreClient()
            val manyProjectsClient = object : GoatCoreClient by preview {
                override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> =
                    CoreValueResult.Success(
                        (1..9).map { index ->
                            PaletteProject(
                                environmentId = "host-mac-lan",
                                id = "proj-$index",
                                title = "project-$index",
                                workspaceRoot = "~/Developer/project-$index",
                            )
                        },
                    )
            }
            val vm = ThreadsViewModel(coreClient = manyProjectsClient, scope = backgroundScope)
            assertTrue(usesProjectSheet(vm.uiState.value.availableProjects.size))
            assertEquals(9, vm.uiState.value.availableProjects.size)

            // Preview client exposes 1 running terminal across machines, scoped by selected machine.
            val previewVm = ThreadsViewModel(coreClient = preview, scope = backgroundScope)
            assertEquals(1, previewVm.uiState.value.runningTerminalsCount)
            previewVm.selectMachine("host-cc03-ts")
            assertEquals(0, previewVm.uiState.value.runningTerminalsCount)

            // Unbound client has no terminal summary seam -> count stays null (not fake 0).
            val unboundVm = ThreadsViewModel(coreClient = UnboundGoatCoreClient(), scope = backgroundScope)
            assertNull(unboundVm.uiState.value.runningTerminalsCount)

            assertEquals(
                2,
                countRunningTerminals(
                    listOf(
                        TerminalStatus.RUNNING,
                        TerminalStatus.STARTING,
                        TerminalStatus.EXITED,
                        TerminalStatus.ERROR,
                        TerminalStatus.CLOSED,
                    ),
                ),
            )
        }

    @Test
    fun connectionPillFollowsRnQuietDefaultAndDegradedCopy() {
        assertNull(
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Connected("h1", "Mac Studio", "LAN"),
                isOffline = false,
                isLoading = false,
                hasMachines = true,
            ),
        )
        assertEquals(
            ThreadsConnectionPill("Syncing…", ThreadsConnectionPillKind.SYNCING),
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Connected("h1", "Mac Studio", "LAN"),
                isOffline = false,
                isLoading = true,
                hasMachines = true,
            ),
        )
        assertEquals(
            ThreadsConnectionPill("Offline", ThreadsConnectionPillKind.DEGRADED),
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Connected("h1", "Mac Studio", "LAN"),
                isOffline = true,
                isLoading = false,
                hasMachines = true,
            ),
        )
        assertEquals(
            ThreadsConnectionPill("Reconnecting to Mac Studio", ThreadsConnectionPillKind.DEGRADED),
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Reconnecting("Mac Studio", 2),
                isOffline = false,
                isLoading = false,
                hasMachines = true,
            ),
        )
        assertEquals(
            ThreadsConnectionPill("Computer unreachable", ThreadsConnectionPillKind.DEGRADED),
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Error("Timeout"),
                isOffline = false,
                isLoading = false,
                hasMachines = true,
            ),
        )
        assertNull(
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Unbound("Not linked"),
                isOffline = false,
                isLoading = false,
                hasMachines = false,
            ),
        )
        assertNotNull(
            resolveThreadsConnectionPill(
                connectionState = CoreConnectionState.Disconnected,
                isOffline = false,
                isLoading = false,
                hasMachines = true,
            ),
        )
    }
}
