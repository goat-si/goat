package si.goat.mobile.ui

import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotScheduleOutcome
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxUnreachableMachine
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.inbox.InboxCountKind
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.features.inbox.requiresBiometricProtection
import si.goat.mobile.features.library.memory.LibraryViewModel
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.features.threads.list.ThreadsEmptyActionKind
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.toThreadsCatalogEmptyInput
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.workspaceNavigableLibrarySections
import si.goat.mobile.navigation.GoatRouteName
import java.io.File

/**
 * Wave 7C-Android (Audit-N1) quality, security, and Recessed Precision PHIL-01..07 regression tests
 * covering Core 4 Tabs, Workspace Shell, and Pairing.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class Wave7CCoreTabsQualityTest {

    // ---- P0-4: No duplicate Pairing triggers in top bar ----

    @Test
    fun p0_4_workspaceHeaderHasNoDuplicatePairingTriggers() {
        val shell = source("navigation/WorkspaceShell.kt")
        assertTrue("Bots uses its own new-bot header action", shell.contains("BotsTabHeaderTrailing"))
        val headerCalls = Regex("""WorkspaceTabHeader\s*\([\s\S]*?\n\s*\)""").findAll(shell).toList()
        assertTrue("expected WorkspaceTabHeader usages in WorkspaceShell.kt", headerCalls.isNotEmpty())
        headerCalls.forEach { match ->
            val block = match.value
            val pairingCount = Regex("""\bonOpenPairing\b""").findAll(block).count()
            assertTrue(
                "P0-4: WorkspaceTabHeader must not wire onOpenPairing to both leading and trailing actions (found $pairingCount):\n$block",
                pairingCount <= 1,
            )
            assertFalse(
                "P0-4: trailing header action must not duplicate settings/pair icon for pairing",
                block.contains("R.drawable.ic_goat_settings") && block.contains("action_pair_machine"),
            )
        }
    }

    // ---- P0-5: Inbox double-tap guard, fail-closed biometric auth & live revalidation ----

    @Test
    fun p0_5_inboxFailClosedBiometricAuthorizationEnforcesDefaultCancelDenyAndAuthorized() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val protectedItem = client.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            assertTrue("approval with command must be protected", protectedItem.requiresBiometricProtection())

            // 1. Default InboxViewModel fails closed without an explicit device biometric authorizer.
            val failClosedVm = InboxViewModel(coreClient = client, scope = backgroundScope)
            failClosedVm.respondApproval(protectedItem, approve = true)
            assertEquals(2, client.workspace.value.needsYouCount)
            assertNull(client.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel)
            assertNotNull(failClosedVm.uiState.value.feedbackMessage)

            // 2. Cancelled biometric prompt blocks approval.
            val cancelledVm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { InboxBiometricOutcome.Cancelled },
            )
            cancelledVm.respondApproval(protectedItem, approve = true)
            assertEquals(2, client.workspace.value.needsYouCount)
            assertEquals("Biometric approval cancelled.", cancelledVm.uiState.value.feedbackMessage)

            // 3. Denied biometric prompt blocks approval.
            val deniedVm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer {
                    InboxBiometricOutcome.Denied("Biometric did not match.")
                },
            )
            deniedVm.respondApproval(protectedItem, approve = true)
            assertEquals(2, client.workspace.value.needsYouCount)
            assertEquals("Biometric did not match.", deniedVm.uiState.value.feedbackMessage)

            // 4. Denying an approval (approve = false) does NOT require biometric verification.
            val denyClient = PreviewGoatCoreClient()
            val denyVm = InboxViewModel(coreClient = denyClient, scope = backgroundScope)
            denyVm.respondApproval("appr-release-1", approve = false)
            assertEquals(1, denyClient.workspace.value.needsYouCount)
            assertEquals(
                "Denied",
                denyClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel,
            )

            // 5. Verified biometric authorization allows approval when snapshot stays valid.
            val authorizedVm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { InboxBiometricOutcome.Authorized },
            )
            authorizedVm.respondApproval(protectedItem, approve = true)
            assertEquals(1, client.workspace.value.needsYouCount)
            assertEquals(
                "Approved",
                client.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel,
            )
        }

    @Test
    fun p0_5_inboxDoubleTapGuardAndLiveSnapshotRevalidationPreventStaleApproval() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val protectedItem = client.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val gate = CompletableDeferred<InboxBiometricOutcome>()
            var authInvocations = 0

            val vm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer {
                    authInvocations++
                    gate.await()
                },
            )

            // Fire first approval and verify inFlightItemIds blocks duplicate taps on same item.
            vm.respondApproval(protectedItem, approve = true)
            assertTrue("appr-release-1" in vm.uiState.value.inFlightItemIds)
            vm.respondApproval(protectedItem, approve = true)
            vm.snooze(protectedItem.id, "2h")
            assertEquals("inFlightItemIds must suppress duplicate rapid taps", 1, authInvocations)

            // Concurrently deny the item while the biometric prompt is still open.
            client.respondToInboxItem(protectedItem.id, approve = false)
            assertEquals(
                "Denied",
                client.workspace.value.inboxItems.first { it.id == protectedItem.id }.resolvedLabel,
            )

            // Complete biometric auth -> live snapshot revalidation MUST refuse to overwrite Denied.
            gate.complete(InboxBiometricOutcome.Authorized)
            assertFalse("inFlightItemIds must clear after completion", "appr-release-1" in vm.uiState.value.inFlightItemIds)
            assertEquals(
                "Denied",
                client.workspace.value.inboxItems.first { it.id == protectedItem.id }.resolvedLabel,
            )
            assertTrue(
                "expected stale-decision rejection message, got: ${vm.uiState.value.feedbackMessage}",
                vm.uiState.value.feedbackMessage.orEmpty().contains("changed or was already resolved"),
            )
        }

    @Test
    fun p0_5_inboxRevalidationFailsClosedWhenOfflineAndStructuralChecksHold() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val protectedItem = client.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val gate = CompletableDeferred<InboxBiometricOutcome>()

            val vm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { gate.await() },
            )
            vm.respondApproval(protectedItem, approve = true)
            client.setOfflineMode(true)
            gate.complete(InboxBiometricOutcome.Authorized)

            assertFalse("appr-release-1" in vm.uiState.value.inFlightItemIds)
            assertNull(
                "offline revalidation failure must fail closed without approving",
                client.workspace.value.inboxItems.first { it.id == protectedItem.id }.resolvedLabel,
            )
            assertTrue(
                vm.uiState.value.feedbackMessage.orEmpty().contains("Unable to verify live decision state"),
            )

            val vmSrc = source("features/inbox/InboxViewModel.kt")
            val uiStateSrc = source("features/inbox/InboxUiState.kt")
            val inboxScreenSrc = source("features/inbox/InboxScreen.kt")
            assertTrue("P0-5: InboxUiState must expose inFlightItemIds", uiStateSrc.contains("inFlightItemIds"))
            assertTrue("P0-5: InboxViewModel must maintain inFlightItemIds", vmSrc.contains("inFlightItemIds"))
            assertTrue("P0-5: InboxViewModel must default to FailClosedInboxBiometricAuthorizer", vmSrc.contains("FailClosedInboxBiometricAuthorizer"))
            assertTrue("P0-5: InboxViewModel must revalidate live inboxItems", vmSrc.contains("refreshWorkspace()") && vmSrc.contains("inboxItems"))
            assertFalse("P0-5: InboxScreen does not expose legacy approval controls", inboxScreenSrc.contains("respondApproval("))
        }

    @Test
    fun p0_5_cgate_staleUnprotectedMetadataCannotBypassBiometricAuth() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val liveProtected = client.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val spoofedUnprotected = liveProtected.copy(
                kind = InboxItemKind.DECISION,
                commandPreview = null,
            )
            assertFalse("spoofed metadata looks unprotected", spoofedUnprotected.requiresBiometricProtection())

            // Default fail-closed authorizer MUST reject stale/spoofed metadata for a live protected approval.
            val vm = InboxViewModel(coreClient = client, scope = backgroundScope)
            vm.respondApproval(spoofedUnprotected, approve = true)

            assertEquals(2, client.workspace.value.needsYouCount)
            assertNull(client.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel)
            assertNotNull(vm.uiState.value.feedbackMessage)

            // Non-approval/decision item kind (e.g., QUESTION) is rejected cleanly.
            val question = client.workspace.value.inboxItems.first { it.id == "ask-privacy-1" }
            vm.respondApproval(question, approve = true)
            assertEquals(2, client.workspace.value.needsYouCount)
            assertTrue(vm.uiState.value.feedbackMessage.orEmpty().contains("not an approval"))
        }

    @Test
    fun p0_5_cgate_authExpiredHostSwitchAndAuthorizerExceptionFailClosedSafely() =
        runTest(UnconfinedTestDispatcher()) {
            // 1. AuthExpired during biometric prompt blocks approval.
            val authExpiredClient = PreviewGoatCoreClient()
            val item1 = authExpiredClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val gate1 = CompletableDeferred<InboxBiometricOutcome>()
            val vm1 = InboxViewModel(
                coreClient = authExpiredClient,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { gate1.await() },
            )
            vm1.respondApproval(item1, approve = true)
            authExpiredClient.simulateConnectionState(
                CoreConnectionState.AuthExpired("Mac Studio (Office)", "Session expired"),
            )
            gate1.complete(InboxBiometricOutcome.Authorized)
            assertFalse("appr-release-1" in vm1.uiState.value.inFlightItemIds)
            assertNull(authExpiredClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel)
            assertTrue(vm1.uiState.value.feedbackMessage.orEmpty().contains("Connection or active environment changed"))

            // 2. Active environment/host switch during biometric prompt blocks approval.
            val hostSwitchClient = PreviewGoatCoreClient()
            val item2 = hostSwitchClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val gate2 = CompletableDeferred<InboxBiometricOutcome>()
            val vm2 = InboxViewModel(
                coreClient = hostSwitchClient,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { gate2.await() },
            )
            vm2.respondApproval(item2, approve = true)
            hostSwitchClient.switchActiveHost("host-cc03-ts")
            gate2.complete(InboxBiometricOutcome.Authorized)
            assertFalse("appr-release-1" in vm2.uiState.value.inFlightItemIds)
            assertNull(hostSwitchClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel)
            assertTrue(vm2.uiState.value.feedbackMessage.orEmpty().contains("Connection or active environment changed"))

            // 3. Uncaught authorizer exception is caught cleanly, sets safe feedback, and clears inFlightItemIds.
            val throwingClient = PreviewGoatCoreClient()
            val item3 = throwingClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }
            val vm3 = InboxViewModel(
                coreClient = throwingClient,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer {
                    throw IllegalStateException("Biometric hardware error")
                },
            )
            vm3.respondApproval(item3, approve = true)
            assertFalse("appr-release-1" in vm3.uiState.value.inFlightItemIds)
            assertNull(throwingClient.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel)
            assertEquals("Biometric hardware error", vm3.uiState.value.feedbackMessage)

            // 4. Refresh exception is also caught safely with feedback.
            val throwingRefreshClient = ThrowingRefreshCoreClient(PreviewGoatCoreClient())
            val vm4 = InboxViewModel(coreClient = throwingRefreshClient, scope = backgroundScope)
            vm4.refresh()
            assertEquals("Network transport reset", vm4.uiState.value.feedbackMessage)
            val threadsVm = ThreadsViewModel(coreClient = throwingRefreshClient, scope = backgroundScope)
            threadsVm.refresh()
            assertEquals("Network transport reset", threadsVm.uiState.value.feedbackMessage)
        }

    // ---- P0-6: Inbox & Threads explicit error states + Retry ----

    @Test
    fun p0_6_inboxAndThreadsEmptyStatesExposeErrorsAndRetryCallsRefreshWorkspace() =
        runTest(UnconfinedTestDispatcher()) {
            // Inbox queue never collapses unreachable machines or loading state into an empty queue.
            val unreachableQueue = InboxQueueSnapshot(
                items = emptyList(),
                isLoading = false,
                unreachable = listOf(InboxUnreachableMachine("host-mac-lan", "Relay TLS handshake failed")),
            )
            assertTrue(unreachableQueue.unreachable.isNotEmpty())
            assertEquals("Relay TLS handshake failed", unreachableQueue.unreachable.single().message)

            val loadingQueueState = InboxQueueState(
                items = listOf(
                    InboxQueueItem(
                        id = "approval",
                        kind = InboxQueueKind.APPROVAL,
                        machineId = "host-mac-lan",
                        machineLabel = "Mac Studio",
                        threadTitle = "Release checks",
                        title = "Run checks",
                    ),
                ),
                isLoading = true,
            )
            assertEquals(InboxCountKind.LOADED to 1, loadingQueueState.count)

            val needsYouQueueState = loadingQueueState.copy(isLoading = false)
            assertEquals(InboxCountKind.NEED_YOU to 1, needsYouQueueState.count)

            val withAgentsQueueState = InboxQueueState(
                items = listOf(loadingQueueState.items.single().copy(routedToAgent = true)),
                isLoading = false,
            )
            assertEquals(InboxCountKind.WITH_AGENTS to 1, withAgentsQueueState.count)
            assertNull(InboxQueueState(items = emptyList(), isLoading = false).count)

            // Threads empty state follows RN home-empty-state.ts: Error & AuthExpired expose
            // "Environment unavailable" with explicit Retry (never swallowed as "No threads yet").
            val threadsErr = deriveThreadsEmptyState(
                toThreadsCatalogEmptyInput(
                    connectionState = CoreConnectionState.Error("Socket timed out"),
                    isOffline = false,
                    isLoading = false,
                    hasConnections = true,
                    hasLoadedShellSnapshot = false,
                ),
                projectCount = 0,
            )
            assertEquals("Environment unavailable", threadsErr.title)
            assertEquals(ThreadsEmptyActionKind.RETRY, threadsErr.actionKind)
            assertEquals("Socket timed out", threadsErr.detail)

            val threadsAuth = deriveThreadsEmptyState(
                toThreadsCatalogEmptyInput(
                    connectionState = CoreConnectionState.AuthExpired("Mac Studio", "Re-authenticate host"),
                    isOffline = false,
                    isLoading = false,
                    hasConnections = true,
                    hasLoadedShellSnapshot = false,
                ),
                projectCount = 0,
            )
            assertEquals("Environment unavailable", threadsAuth.title)
            assertEquals(ThreadsEmptyActionKind.RETRY, threadsAuth.actionKind)
            assertEquals("Re-authenticate host", threadsAuth.detail)

            // Refresh wiring on both InboxViewModel and ThreadsViewModel calls coreClient.refreshWorkspace().
            val countingClient = RefreshCountingCoreClient(PreviewGoatCoreClient())
            val inboxVm = InboxViewModel(coreClient = countingClient, scope = backgroundScope)
            val threadsVm = ThreadsViewModel(coreClient = countingClient, scope = backgroundScope)

            inboxVm.refresh()
            assertEquals(1, countingClient.refreshCalls)
            threadsVm.refresh()
            assertEquals(2, countingClient.refreshCalls)

            // Offline refresh surfaces honest feedback instead of failing silently.
            countingClient.delegate.setOfflineMode(true)
            inboxVm.refresh()
            assertNotNull(inboxVm.uiState.value.feedbackMessage)
            threadsVm.refresh()
            assertNotNull(threadsVm.uiState.value.feedbackMessage)

            val inboxScreen = source("features/inbox/InboxScreen.kt")
            val threadsScreen = source("features/threads/list/ThreadsScreen.kt")
            val threadsEmptyBody = source("features/threads/list/ThreadsEmptyBody.kt")
            assertTrue(
                "P0-6: InboxScreen must guard empty state on unreachable machines and loading",
                inboxScreen.contains("queue.unreachable.isEmpty()") && inboxScreen.contains("GoatInboxUnreachable("),
            )
            assertTrue("P0-6: ThreadsScreen must wire Retry", threadsScreen.contains("onRetry = activeViewModel::refresh") && threadsEmptyBody.contains("threads_empty_action_retry"))
            // TICKET-09 / U2-19: RN Threads has no invented cached-connection banner; it mounts OfflineHubRecoveryBanner instead.
            assertFalse("TICKET-09: ThreadsScreen must not render fabricated cached-thread banner", threadsScreen.contains("resolveThreadsConnectionBanner"))
            assertTrue("U1-33: ThreadsScreen must mount RN OfflineHubRecoveryBanner", threadsScreen.contains("OfflineHubRecoveryBanner"))

            // C-Gate P1: Error/AuthExpired keep Retry visible even while isLoading == true (without snapshot).
            assertEquals(
                ThreadsEmptyActionKind.RETRY,
                deriveThreadsEmptyState(
                    toThreadsCatalogEmptyInput(
                        connectionState = CoreConnectionState.AuthExpired("Mac", "Expired"),
                        isOffline = false,
                        isLoading = true,
                        hasConnections = true,
                        hasLoadedShellSnapshot = false,
                    ),
                    projectCount = 0,
                ).actionKind,
            )

            // RN Connect your hub when no saved environments exist.
            val noConnections = deriveThreadsEmptyState(
                ThreadsCatalogEmptyInput(hasConnections = false),
                projectCount = 0,
            )
            assertEquals("Connect your hub", noConnections.title)
            assertEquals(ThreadsEmptyActionKind.PAIR, noConnections.actionKind)
        }

    // ---- P0-7: Hoisted tab ViewModels & no dead Library disclosure rows ----

    @Test
    fun p0_7_tabViewModelsAreHoistedAtShellScopeAndNoDeadLibraryChevrons() =
        runTest(UnconfinedTestDispatcher()) {
            // Only Library sections with a registered destination are navigable. Archive used to switch the
            // Threads filter, a substitute RN does not have (LibraryTabScreen.tsx:383-385, pass-3 N1-03).
            assertEquals(setOf(LibrarySectionId.PULL_REQUESTS), workspaceNavigableLibrarySections { true })
            assertEquals(emptySet<LibrarySectionId>(), workspaceNavigableLibrarySections { it != GoatRouteName.PullRequests })

            // Hoisted ViewModels mutate state in place cleanly (RN search + filter parity).
            val client = PreviewGoatCoreClient()
            val threadsVm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
            assertFalse(threadsVm.uiState.value.isSearchOpen)
            threadsVm.openSearch()
            assertTrue(threadsVm.uiState.value.isSearchOpen)
            threadsVm.updateSearchQuery("backoff")
            assertEquals(1, threadsVm.uiState.value.flatThreads.size)
            threadsVm.cancelSearch()
            assertFalse(threadsVm.uiState.value.isSearchOpen)
            assertEquals("", threadsVm.uiState.value.searchQuery)

            threadsVm.selectMachine("host-cc03-ts")
            assertEquals("host-cc03-ts", threadsVm.uiState.value.selectedMachineId)
            assertEquals(1, threadsVm.uiState.value.flatThreads.size)
            threadsVm.resetThreadFilters()
            assertNull(threadsVm.uiState.value.selectedMachineId)
            assertEquals(3, threadsVm.uiState.value.flatThreads.size)

            val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
            val libraryVm = LibraryViewModel(
                coreClient = client,
                cutoverStateFlow = cutoverFlow,
                onRetryCutover = {},
                isPreviewDemoActive = false,
                scope = backgroundScope,
            )
            assertFalse(libraryVm.uiState.value.isPreviewDemoActive)
            libraryVm.setPreviewDemoActive(true)
            assertTrue(libraryVm.uiState.value.isPreviewDemoActive)

            val shell = source("navigation/WorkspaceTabViewModelsHolder.kt")
            val libraryComponents = source("designsystem/components/GoatLibraryComponents.kt")
            val libraryDestination = source("features/library/memory/LibraryDestination.kt")
            assertTrue(
                "P0-7: WorkspaceShell must retain each tab state above overlay/tab branches",
                shell.contains("WorkspaceTabViewModels") &&
                    shell.contains("BotsTabState(") &&
                    shell.contains("ThreadsViewModel(") &&
                    shell.contains("InboxViewModel(") &&
                    shell.contains("LibraryViewModel("),
            )
            assertTrue(
                "P0-7: GoatLibraryRow and LibraryDestination must gate clickability and navigation on registered routes",
                libraryComponents.contains("if (onClick != null)") &&
                    libraryDestination.contains("navigator.canOpen("),
            )
        }

    private class ThrowingRefreshCoreClient(
        val delegate: PreviewGoatCoreClient,
    ) : GoatCoreClient by delegate {
        override suspend fun refreshWorkspace(): CoreActionResult {
            throw RuntimeException("Network transport reset")
        }
    }

    private class RefreshCountingCoreClient(
        val delegate: PreviewGoatCoreClient,
    ) : GoatCoreClient by delegate {
        var refreshCalls: Int = 0

        override suspend fun refreshWorkspace(): CoreActionResult {
            refreshCalls++
            return delegate.refreshWorkspace()
        }
    }

    private fun source(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }
}
