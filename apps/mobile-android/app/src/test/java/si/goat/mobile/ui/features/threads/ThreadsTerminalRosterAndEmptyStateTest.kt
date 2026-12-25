package si.goat.mobile.ui.features.threads

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.list.OfflineHubBannerEnvironment
import si.goat.mobile.features.threads.list.OfflineHubRecoveryKind
import si.goat.mobile.features.threads.list.TerminalRosterStatus
import si.goat.mobile.features.threads.list.TerminalRowBadge
import si.goat.mobile.features.threads.list.TerminalStatusFilter
import si.goat.mobile.features.threads.list.ThreadsCatalogConnectionPhase
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.features.threads.list.ThreadsEmptyActionKind
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.countTerminalsByStatus
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.deriveThreadsFilteredEmptyState
import si.goat.mobile.features.threads.list.evaluateOfflineHubRecovery
import si.goat.mobile.features.threads.list.filterTerminalsByStatus
import si.goat.mobile.features.threads.list.isSleepProneMachine
import si.goat.mobile.features.threads.list.machineTransportId
import si.goat.mobile.features.threads.list.remoteMachineKey
import si.goat.mobile.features.threads.list.terminalBasename
import si.goat.mobile.features.threads.list.terminalMatchesMachine
import si.goat.mobile.features.threads.list.terminalRowDetail
import si.goat.mobile.features.threads.list.terminalRowHeadline
import si.goat.mobile.features.threads.list.terminalRowStatusBadge

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class ThreadsTerminalRosterAndEmptyStateTest {

    @Test
    fun terminalClassificationCountsFilterBadgesAndBasenamesFollowRn() {
        val sessions = listOf(
            ThreadsTerminalSummary(
                sessionId = "t-run",
                environmentId = "host-mac-lan",
                threadId = "thread-m3b",
                title = "zsh",
                cwd = "/Users/jun/Developer/goat/",
                status = TerminalStatus.RUNNING,
                hasRunningSubprocess = true,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-ready",
                environmentId = "host-mac-lan",
                threadId = "thread-m3b",
                title = "zsh",
                cwd = "C:\\work\\goat-win\\",
                status = TerminalStatus.RUNNING,
                hasRunningSubprocess = false,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-needs",
                environmentId = "host-cc03-ts",
                threadId = "thread-pen-relay",
                title = "ssh",
                cwd = "/srv/goat/nightly",
                status = TerminalStatus.RUNNING,
                needsYou = true,
                programState = "blocked",
                programStateTitle = "Approve deploy",
                programStateMessage = "Waiting for confirmation",
            ),
            ThreadsTerminalSummary(
                sessionId = "t-exited",
                environmentId = "host-cloud-pen",
                threadId = "thread-fleet-sync",
                title = "release",
                cwd = "/opt/goat/docs",
                status = TerminalStatus.EXITED,
            ),
            ThreadsTerminalSummary(
                sessionId = "t-err",
                environmentId = "host-cc03-ts",
                threadId = "thread-pen-relay",
                title = "relay",
                cwd = "/tmp/foo\\bar",
                status = TerminalStatus.ERROR,
            ),
        )

        val counts = countTerminalsByStatus(sessions)
        assertEquals(5, counts.all)
        assertEquals(1, counts.needsYou)
        assertEquals(2, counts.running)
        assertEquals(2, counts.exited)

        assertEquals(5, filterTerminalsByStatus(sessions, TerminalStatusFilter.ALL).size)
        assertEquals(listOf("t-needs"), filterTerminalsByStatus(sessions, TerminalStatusFilter.NEEDS_YOU).map { it.sessionId })
        assertEquals(listOf("t-run", "t-ready"), filterTerminalsByStatus(sessions, TerminalStatusFilter.RUNNING).map { it.sessionId })
        assertEquals(listOf("t-exited", "t-err"), filterTerminalsByStatus(sessions, TerminalStatusFilter.EXITED).map { it.sessionId })

        assertEquals(TerminalRowBadge(TerminalRosterStatus.RUNNING, "Running"), terminalRowStatusBadge(sessions[0]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.RUNNING, "Ready"), terminalRowStatusBadge(sessions[1]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.NEEDS_YOU, "Needs you"), terminalRowStatusBadge(sessions[2]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.EXITED, "Exited"), terminalRowStatusBadge(sessions[3]))
        assertEquals(TerminalRowBadge(TerminalRosterStatus.EXITED, "Error"), terminalRowStatusBadge(sessions[4]))

        assertEquals("goat", terminalBasename("/Users/jun/Developer/goat/"))
        assertEquals("/", terminalBasename("/"))
        assertEquals("goat-win", terminalBasename("C:\\work\\goat-win\\"))
        assertEquals("dir", terminalBasename("\\\\server\\share\\dir"))
        assertEquals("foo\\bar", terminalBasename("/tmp/foo\\bar"))

        val threadTitles = mapOf("thread-m3b" to "M3-B Android MVP")
        assertEquals("Approve deploy", terminalRowHeadline(sessions[2], threadTitles))
        assertEquals("M3-B Android MVP", terminalRowHeadline(sessions[0], threadTitles))
        assertEquals("Thread", terminalRowHeadline(sessions[3], threadTitles))
        assertEquals("nightly · Waiting for confirmation", terminalRowDetail(sessions[2]))
        assertEquals("goat", terminalRowDetail(sessions[0]))
    }

    @Test
    fun terminalMachineMatchingMatchesRnRemoteKeysStrictly() {
        val envId = "host-mac-lan"
        val nodeKey = remoteMachineKey(envId, "node-linux-01")
        val otherNodeKey = remoteMachineKey(envId, "node-linux-02")
        val remoteThread = "goat2-remote:node-linux-01:thr-42"

        assertEquals(envId, machineTransportId(envId))
        assertEquals(envId, machineTransportId(nodeKey))

        // Null selection matches both local and relayed terminals.
        assertTrue(terminalMatchesMachine(null, envId, "thread-m3b"))
        assertTrue(terminalMatchesMachine(null, envId, remoteThread))

        // Local machine selection matches local terminals only, never relayed terminals.
        assertTrue(terminalMatchesMachine(envId, envId, "thread-m3b"))
        assertFalse(terminalMatchesMachine(envId, envId, remoteThread))

        // Remote machine selection matches only that exact environmentId + nodeId.
        assertTrue(terminalMatchesMachine(nodeKey, envId, remoteThread))
        assertFalse(terminalMatchesMachine(otherNodeKey, envId, remoteThread))
        assertFalse(terminalMatchesMachine(nodeKey, envId, "thread-m3b"))
        assertFalse(terminalMatchesMachine(nodeKey, "other-env", remoteThread))
    }

    @Test
    fun previewClientProvidesRunningNeedsYouAndExitedTerminalsWhileUnboundHasNone() =
        runTest(UnconfinedTestDispatcher()) {
            val preview = PreviewGoatCoreClient()
            val previewVm = ThreadsViewModel(coreClient = preview, scope = backgroundScope)

            val counts = countTerminalsByStatus(previewVm.uiState.value.terminalRoster)
            assertTrue("Expected at least one running terminal in preview fixtures", counts.running >= 1)
            assertTrue("Expected at least one needs-you terminal in preview fixtures", counts.needsYou >= 1)
            assertTrue("Expected at least one exited terminal in preview fixtures", counts.exited >= 1)
            assertEquals(1, previewVm.uiState.value.runningTerminalsCount)

            previewVm.selectMachine("host-cc03-ts")
            assertTrue(previewVm.uiState.value.terminalRoster.all { it.environmentId == "host-cc03-ts" })
            assertEquals(listOf("host-cc03-ts"), previewVm.uiState.value.connectedTerminalMachines.map { it.id })

            val unboundVm = ThreadsViewModel(coreClient = UnboundGoatCoreClient(), scope = backgroundScope)
            assertTrue(unboundVm.uiState.value.terminalRoster.isEmpty())
            assertNull(unboundVm.uiState.value.runningTerminalsCount)
        }

    @Test
    fun emptyStateSelectionCoversEveryRnConnectionAndCatalogState() {
        val loadingEnvs = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(isLoadingConnections = true),
            projectCount = 0,
        )
        assertEquals("Loading environments", loadingEnvs.title)
        assertTrue(loadingEnvs.showSkeleton)
        assertNull(loadingEnvs.actionKind)

        val noConnections = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(hasConnections = false),
            projectCount = 0,
        )
        assertEquals("Connect your computer", noConnections.title)
        assertEquals(ThreadsEmptyActionKind.PAIR, noConnections.actionKind)
        assertFalse(noConnections.showSkeleton)

        val unsupported = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                connectionPhase = ThreadsCatalogConnectionPhase.UNSUPPORTED,
                hasLoadedShellSnapshot = false,
            ),
            projectCount = 0,
        )
        assertEquals("Client not supported", unsupported.title)
        assertEquals(ThreadsEmptyActionKind.MANAGE_MACHINES, unsupported.actionKind)

        val offlineUnavailable = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                connectionPhase = ThreadsCatalogConnectionPhase.OFFLINE,
                isOffline = true,
                hasLoadedShellSnapshot = false,
            ),
            projectCount = 0,
        )
        assertEquals("Environment unavailable", offlineUnavailable.title)
        assertTrue(offlineUnavailable.detail.contains("phone is offline"))
        assertEquals(ThreadsEmptyActionKind.RETRY, offlineUnavailable.actionKind)

        val errorUnavailable = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                connectionPhase = ThreadsCatalogConnectionPhase.ERROR,
                connectionError = "Relay TLS handshake failed",
                hasLoadedShellSnapshot = false,
            ),
            projectCount = 0,
        )
        assertEquals("Environment unavailable", errorUnavailable.title)
        assertEquals("Relay TLS handshake failed", errorUnavailable.detail)
        assertEquals(ThreadsEmptyActionKind.RETRY, errorUnavailable.actionKind)

        val loadingThreads = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                hasReadyEnvironment = true,
                hasSyncingConnectedEnvironment = true,
                connectionPhase = ThreadsCatalogConnectionPhase.CONNECTED,
            ),
            projectCount = 0,
        )
        assertEquals("Loading threads", loadingThreads.title)
        assertTrue(loadingThreads.showSkeleton)
        assertNull(loadingThreads.actionKind)

        val connectingEnv = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                hasReadyEnvironment = false,
                hasConnectingEnvironment = true,
                connectionPhase = ThreadsCatalogConnectionPhase.CONNECTING,
            ),
            projectCount = 0,
        )
        assertEquals("Connecting to environment", connectingEnv.title)
        assertTrue(connectingEnv.showSkeleton)
        assertNull(connectingEnv.actionKind)

        val noProjects = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                hasReadyEnvironment = true,
                hasLoadedShellSnapshot = true,
                connectionPhase = ThreadsCatalogConnectionPhase.CONNECTED,
            ),
            projectCount = 0,
        )
        assertEquals("No projects found", noProjects.title)
        assertEquals(ThreadsEmptyActionKind.NEW_THREAD, noProjects.actionKind)

        val noThreadsReady = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                hasReadyEnvironment = true,
                hasLoadedShellSnapshot = true,
                connectionPhase = ThreadsCatalogConnectionPhase.CONNECTED,
            ),
            projectCount = 2,
        )
        assertEquals("No threads yet", noThreadsReady.title)
        assertEquals(ThreadsEmptyActionKind.NEW_THREAD, noThreadsReady.actionKind)

        val noThreadsNotReady = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(
                hasConnections = true,
                hasReadyEnvironment = false,
                hasLoadedShellSnapshot = true,
                connectionPhase = ThreadsCatalogConnectionPhase.AVAILABLE,
            ),
            projectCount = 2,
        )
        assertEquals("No threads yet", noThreadsNotReady.title)
        assertEquals(ThreadsEmptyActionKind.RETRY, noThreadsNotReady.actionKind)
    }

    @Test
    fun filteredEmptyStatesAndMessageSearchPendingFailureFollowRn() =
        runTest(UnconfinedTestDispatcher()) {
            val pending = deriveThreadsFilteredEmptyState(
                searchQuery = "relay",
                isSearchPending = true,
                searchFailed = false,
                selectedProjectTitle = null,
                selectedMachineLabel = null,
            )
            assertEquals("Searching thread messages…", pending.title)
            assertEquals("Looking for \"relay\" in messages.", pending.detail)
            assertFalse(pending.offersNewThread)

            val failed = deriveThreadsFilteredEmptyState(
                searchQuery = "relay",
                isSearchPending = false,
                searchFailed = true,
                selectedProjectTitle = null,
                selectedMachineLabel = null,
            )
            assertEquals("Search failed", failed.title)
            assertEquals(
                "Couldn't search messages for \"relay\". Change the search to try again.",
                failed.detail,
            )

            val noResults = deriveThreadsFilteredEmptyState(
                searchQuery = "nonexistent",
                isSearchPending = false,
                searchFailed = false,
                selectedProjectTitle = null,
                selectedMachineLabel = null,
            )
            assertEquals("No results", noResults.title)
            assertEquals("No threads matching \"nonexistent\".", noResults.detail)

            val projectScoped = deriveThreadsFilteredEmptyState(
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                selectedProjectTitle = "goat-docs",
                selectedMachineLabel = "Mac Studio (Office)",
            )
            assertEquals("No threads in goat-docs", projectScoped.title)
            assertEquals("Choose another project or create a new task.", projectScoped.detail)

            val machineScoped = deriveThreadsFilteredEmptyState(
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                selectedProjectTitle = null,
                selectedMachineLabel = "Mac Studio (Office)",
            )
            assertEquals("No threads in Mac Studio (Office)", machineScoped.title)
            assertEquals("Choose another environment or create a new task.", machineScoped.detail)

            val unscoped = deriveThreadsFilteredEmptyState(
                searchQuery = "",
                isSearchPending = false,
                searchFailed = false,
                selectedProjectTitle = null,
                selectedMachineLabel = null,
            )
            assertEquals("No threads yet", unscoped.title)
            assertTrue(unscoped.offersNewThread)

            // ViewModel wires searchThreadMessages pending & failure states.
            val gate = CompletableDeferred<CoreValueResult<List<ThreadMessageSearchMatch>>>()
            val preview = PreviewGoatCoreClient()
            val searchClient = object : GoatCoreClient by preview {
                override suspend fun searchThreadMessages(
                    environmentIds: List<String>,
                    query: String,
                ): CoreValueResult<List<ThreadMessageSearchMatch>> = gate.await()
            }
            val vm = ThreadsViewModel(coreClient = searchClient, scope = backgroundScope)
            vm.openSearch()
            vm.updateSearchQuery("unmatched-query")
            assertTrue(vm.uiState.value.isSearchPending)
            assertFalse(vm.uiState.value.searchFailed)

            gate.complete(CoreValueResult.Failure("Search index unavailable"))
            assertFalse(vm.uiState.value.isSearchPending)
            assertTrue(vm.uiState.value.searchFailed)

            vm.cancelSearch()
            assertFalse(vm.uiState.value.isSearchPending)
            assertFalse(vm.uiState.value.searchFailed)
        }

    @Test
    fun offlineHubRecoveryBannerEvaluatesStandbyPromotionAndPhoneOfflineRules() {
        val offlineHub = OfflineHubBannerEnvironment(
            environmentId = "hub-1",
            label = "Mac Studio",
            isOnline = false,
            isEnabled = true,
            connectionState = "error",
        )
        val laptopStandby = OfflineHubBannerEnvironment(
            environmentId = "lap-1",
            label = "MacBook Pro",
            isOnline = true,
            isEnabled = true,
            connectionState = "connected",
        )
        val serverStandby = OfflineHubBannerEnvironment(
            environmentId = "srv-1",
            label = "cc-03 Linux Server",
            isOnline = true,
            isEnabled = true,
            connectionState = "connected",
        )

        // Not ready -> none.
        assertEquals(
            OfflineHubRecoveryKind.NONE,
            evaluateOfflineHubRecovery(
                catalogReady = false,
                environments = listOf(offlineHub, laptopStandby),
                preferredHubId = "hub-1",
            ).kind,
        )

        // Phone offline (all connections report offline) -> none.
        assertEquals(
            OfflineHubRecoveryKind.NONE,
            evaluateOfflineHubRecovery(
                catalogReady = true,
                environments = listOf(
                    offlineHub.copy(connectionState = "offline"),
                    laptopStandby.copy(isOnline = false, connectionState = "offline"),
                ),
                preferredHubId = "hub-1",
            ).kind,
        )

        // Hub offline with laptop + server online -> recommends server over sleep-prone laptop.
        val withStandby = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub, laptopStandby, serverStandby),
            preferredHubId = "hub-1",
        )
        assertEquals(OfflineHubRecoveryKind.HUB_OFFLINE_STANDBY_AVAILABLE, withStandby.kind)
        assertEquals("srv-1", withStandby.recommendedStandby?.environmentId)
        assertTrue(isSleepProneMachine("MacBook Pro"))
        assertFalse(isSleepProneMachine("Mac Studio"))

        // Hub offline with no online alternatives -> HUB_OFFLINE_NO_STANDBY.
        val noStandby = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub),
            preferredHubId = "hub-1",
        )
        assertEquals(OfflineHubRecoveryKind.HUB_OFFLINE_NO_STANDBY, noStandby.kind)
        assertNull(noStandby.recommendedStandby)

        // Active failover -> FAILED_OVER_TO_STANDBY.
        val failover = evaluateOfflineHubRecovery(
            catalogReady = true,
            environments = listOf(offlineHub, serverStandby),
            preferredHubId = "hub-1",
            activeHubId = "srv-1",
            failedOver = true,
        )
        assertEquals(OfflineHubRecoveryKind.FAILED_OVER_TO_STANDBY, failover.kind)
        assertEquals("srv-1", failover.activeStandby?.environmentId)
    }
}
