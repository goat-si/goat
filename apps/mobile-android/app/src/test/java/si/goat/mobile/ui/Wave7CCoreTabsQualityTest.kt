package si.goat.mobile.ui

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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotScheduleOutcome
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.features.bots.botScheduleOutcomePresentation
import si.goat.mobile.ui.features.bots.botStatusPresentation
import si.goat.mobile.ui.features.bots.formatBotStatusSubtitle
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricOutcome
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.inbox.inboxKindBadgeSpec
import si.goat.mobile.ui.features.inbox.requiresBiometricProtection
import si.goat.mobile.ui.features.inbox.resolveInboxConnectionBanner
import si.goat.mobile.ui.features.inbox.resolveInboxEmptyPresentation
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.threads.ThreadsCatalogEmptyInput
import si.goat.mobile.ui.features.threads.ThreadsEmptyActionKind
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.features.threads.deriveThreadsEmptyState
import si.goat.mobile.ui.features.threads.toThreadsCatalogEmptyInput
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.workspace.WorkspaceHeaderActionKind
import si.goat.mobile.ui.workspace.WorkspaceTab
import si.goat.mobile.ui.workspace.isLibrarySectionNavigable
import si.goat.mobile.ui.workspace.resolveWorkspaceHeaderActionKind
import java.io.File

/**
 * Wave 7C-Android (Audit-N1) quality, security, and Recessed Precision PHIL-01..07 regression tests
 * covering Core 4 Tabs, Workspace Shell, and Pairing.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave7CCoreTabsQualityTest {

    // ---- P0-4: No duplicate Pairing triggers in top bar ----

    @Test
    fun p0_4_workspaceHeaderHasNoDuplicatePairingTriggers() {
        assertEquals(
            WorkspaceHeaderActionKind.REFRESH_BOTS,
            resolveWorkspaceHeaderActionKind(WorkspaceTab.BOTS, hasUnreadInboxDone = false),
        )
        assertEquals(
            WorkspaceHeaderActionKind.SEARCH_THREADS,
            resolveWorkspaceHeaderActionKind(WorkspaceTab.THREADS, hasUnreadInboxDone = false),
        )
        assertEquals(
            WorkspaceHeaderActionKind.MARK_ALL_INBOX_READ,
            resolveWorkspaceHeaderActionKind(WorkspaceTab.INBOX, hasUnreadInboxDone = true),
        )
        assertEquals(
            WorkspaceHeaderActionKind.NONE,
            resolveWorkspaceHeaderActionKind(WorkspaceTab.INBOX, hasUnreadInboxDone = false),
        )
        assertEquals(
            WorkspaceHeaderActionKind.NONE,
            resolveWorkspaceHeaderActionKind(WorkspaceTab.LIBRARY, hasUnreadInboxDone = true),
        )

        val shell = source("ui/workspace/WorkspaceShell.kt")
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

            val vmSrc = source("ui/features/inbox/InboxViewModel.kt")
            val uiStateSrc = source("ui/features/inbox/InboxUiState.kt")
            val componentsSrc = source("ui/features/inbox/InboxComponents.kt")
            assertTrue("P0-5: InboxUiState must expose inFlightItemIds", uiStateSrc.contains("inFlightItemIds"))
            assertTrue("P0-5: InboxViewModel must maintain inFlightItemIds", vmSrc.contains("inFlightItemIds"))
            assertTrue("P0-5: InboxViewModel must default to FailClosedInboxBiometricAuthorizer", vmSrc.contains("FailClosedInboxBiometricAuthorizer"))
            assertTrue("P0-5: InboxViewModel must revalidate live inboxItems", vmSrc.contains("refreshWorkspace()") && vmSrc.contains("inboxItems"))
            assertTrue("P0-5: InboxItemCard must disable controls while in flight", componentsSrc.contains("isInFlight") && componentsSrc.contains("enabled = !isInFlight"))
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
            // Inbox empty state must never swallow Error / AuthExpired / Disconnected as "All caught up".
            val inboxErr = resolveInboxEmptyPresentation(
                CoreConnectionState.Error("Relay TLS handshake failed"),
                isLoading = false,
            )
            assertTrue(inboxErr.isError)
            assertTrue(inboxErr.showRetry)
            assertNotEquals("All caught up", inboxErr.headline)
            assertEquals("Relay TLS handshake failed", inboxErr.detail)

            val inboxAuth = resolveInboxEmptyPresentation(
                CoreConnectionState.AuthExpired("Mac Studio", "Token revoked"),
                isLoading = false,
            )
            assertTrue(inboxAuth.isError)
            assertTrue(inboxAuth.showRetry)
            assertTrue(inboxAuth.showPairing)
            assertNotEquals("All caught up", inboxAuth.headline)

            val inboxDisconnected = resolveInboxEmptyPresentation(
                CoreConnectionState.Disconnected,
                isLoading = false,
            )
            assertNotEquals("All caught up", inboxDisconnected.headline)
            assertTrue(inboxDisconnected.showRetry)

            val inboxConnected = resolveInboxEmptyPresentation(
                CoreConnectionState.Connected("h1", "Mac Studio", "LAN"),
                isLoading = false,
            )
            assertEquals("All caught up", inboxConnected.headline)
            assertFalse(inboxConnected.isError)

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

            val inboxScreen = source("ui/features/inbox/InboxScreen.kt")
            val threadsScreen = source("ui/features/threads/ThreadsScreen.kt")
            val threadsEmptyBody = source("ui/features/threads/ThreadsEmptyBody.kt")
            assertTrue("P0-6: InboxScreen must wire Retry", inboxScreen.contains("onRetry") && inboxScreen.contains("\"Retry\""))
            assertTrue("P0-6: ThreadsScreen must wire Retry", threadsScreen.contains("onRetry = activeViewModel::refresh") && threadsEmptyBody.contains("threads_empty_action_retry"))
            assertTrue("P0-6/C-Gate: InboxScreen must surface cached-data connection banner", inboxScreen.contains("resolveInboxConnectionBanner"))
            // TICKET-09 / U2-19: RN Threads has no invented cached-connection banner; it mounts OfflineHubRecoveryBanner instead.
            assertFalse("TICKET-09: ThreadsScreen must not render fabricated cached-thread banner", threadsScreen.contains("resolveThreadsConnectionBanner"))
            assertTrue("U1-33: ThreadsScreen must mount RN OfflineHubRecoveryBanner", threadsScreen.contains("OfflineHubRecoveryBanner"))

            // C-Gate P1: Error/AuthExpired keep Retry visible even while isLoading == true (without snapshot).
            assertTrue(
                resolveInboxEmptyPresentation(CoreConnectionState.Error("Timeout"), isLoading = true).showRetry,
            )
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
            assertNotNull(resolveInboxConnectionBanner(CoreConnectionState.Error("Relay down")))
            assertNotNull(resolveInboxConnectionBanner(CoreConnectionState.AuthExpired("Mac", "Revoked")))
            assertNotNull(resolveInboxConnectionBanner(CoreConnectionState.Disconnected))
            assertNull(resolveInboxConnectionBanner(CoreConnectionState.Connected("h1", "Mac", "LAN")))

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
            // Only Library sections with real destinations are navigable.
            assertTrue(isLibrarySectionNavigable(LibrarySectionId.PULL_REQUESTS))
            assertTrue(isLibrarySectionNavigable(LibrarySectionId.ARCHIVE))
            assertFalse(isLibrarySectionNavigable(LibrarySectionId.NOTES))
            assertFalse(isLibrarySectionNavigable(LibrarySectionId.ARTIFACTS))
            assertFalse(isLibrarySectionNavigable(LibrarySectionId.MEDIA_STUDIO))
            assertFalse(isLibrarySectionNavigable(LibrarySectionId.USAGE))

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

            val shell = source("ui/workspace/WorkspaceShell.kt")
            val libraryComponents = source("ui/features/library/LibraryComponents.kt")
            assertTrue(
                "P0-7: WorkspaceShell must hoist all 4 tab ViewModels above overlay/tab branches",
                shell.contains("WorkspaceTabViewModels") &&
                    shell.contains("BotsViewModel(") &&
                    shell.contains("ThreadsViewModel(") &&
                    shell.contains("InboxViewModel(") &&
                    shell.contains("LibraryViewModel("),
            )
            assertTrue(
                "P0-7: LibrarySectionCard must only show disclosure chevron when navigable",
                libraryComponents.contains("navigable: Boolean") &&
                    libraryComponents.contains("if (navigable)"),
            )
        }

    // ---- P1: 12sp floor, PHIL-01..07, touch targets, TalkBack ----

    @Test
    fun p1_typographyEnforces12spFloorAndNoSubFloorLabelSmallInOwnedUi() {
        val ownedFiles = listOf(
            "ui/components/GoatCommonComponents.kt",
            "ui/workspace/WorkspaceShell.kt",
            "ui/workspace/WorkspaceTabHeader.kt",
            "ui/workspace/WorkspaceNavChrome.kt",
            "ui/features/bots/BotsScreen.kt",
            "ui/features/bots/BotsComponents.kt",
            "ui/features/threads/ThreadsScreen.kt",
            "ui/features/threads/ThreadsTabHeader.kt",
            "ui/features/threads/ThreadsFilterRow.kt",
            "ui/features/threads/ThreadsComponents.kt",
            "ui/features/threads/ThreadsRowMetaComponents.kt",
            "ui/features/threads/ThreadsRowContextMenu.kt",
            "ui/features/threads/ThreadsActionDialogs.kt",
            "ui/features/threads/ThreadsSectionComponents.kt",
            "ui/features/threads/ThreadsTerminalsView.kt",
            "ui/features/threads/ThreadsEmptyBody.kt",
            "ui/features/threads/OfflineHubRecoveryBanner.kt",
            "ui/components/GoatWorkspaceControls.kt",
            "ui/components/GoatEmptyAndRosterComponents.kt",
            "ui/components/GoatListSectionComponents.kt",
            "ui/components/GoatRowInteractionComponents.kt",
            "ui/features/inbox/InboxScreen.kt",
            "ui/features/inbox/InboxComponents.kt",
            "ui/features/library/LibraryScreen.kt",
            "ui/features/library/LibraryComponents.kt",
        )
        ownedFiles.forEach { path ->
            val content = source(path)
            assertFalse(
                "P1: $path must not use sub-floor 11.sp typography (labelSmall)",
                content.contains("labelSmall"),
            )
            val subFloorSp = Regex("""\b([0-9]|10|11)\.sp\b""").find(content)
            assertTrue(
                "P1: $path must not hardcode <12.sp font size (found ${subFloorSp?.value})",
                subFloorSp == null,
            )
        }
    }

    @Test
    fun p1_defaultIsSilentAndMonochromeRunningAndCompletedRows() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            // PHIL-02: Default / healthy / completed states are silent (null badge).
            assertNull(botStatusPresentation(BotRunStatus.ONLINE, palette))
            assertNull(botStatusPresentation(BotRunStatus.IDLE, palette))
            assertNull(botScheduleOutcomePresentation(BotScheduleOutcome.SUCCESS, palette))
            assertNull(inboxKindBadgeSpec(InboxItemKind.RUN_DONE, palette))

            // PHIL-03: Running states stay monochrome (never chromatic green statusOnline).
            val runningBot = botStatusPresentation(BotRunStatus.RUNNING, palette)!!
            assertNotEquals(palette.statusOnline, runningBot.contentColor)
            assertNotEquals(palette.statusOnline, runningBot.dotColor)

            val runningSchedule = botScheduleOutcomePresentation(BotScheduleOutcome.RUNNING, palette)!!
            assertNotEquals(palette.statusOnline, runningSchedule.contentColor)

            val runningInbox = inboxKindBadgeSpec(InboxItemKind.RUN_ACTIVE, palette)!!
            assertNotEquals(palette.statusOnline, runningInbox.contentColor)

            // Live signals & genuine failures still surface clearly.
            assertEquals(palette.attention, botStatusPresentation(BotRunStatus.NEEDS_ATTENTION, palette)!!.contentColor)
            assertEquals(palette.danger, botScheduleOutcomePresentation(BotScheduleOutcome.FAILED, palette)!!.contentColor)

            // C-Gate P2: Resolved approvals/decisions mute to neutral monochrome (no stale attention tint).
            assertEquals(
                palette.foregroundMuted,
                inboxKindBadgeSpec(InboxItemKind.APPROVAL, palette, isResolved = true)!!.contentColor,
            )
        }

        // C-Gate P2: Idle bot subtitle strips redundant "Idle · " prefix.
        val idleBot = PreviewGoatCoreClient().workspace.value.bots.first { it.status == BotRunStatus.IDLE }
        val subtitle = formatBotStatusSubtitle(idleBot)
        assertFalse("idle bot subtitle must not repeat Idle prefix: $subtitle", subtitle.contains("Idle", ignoreCase = true))
        assertTrue("idle bot subtitle preserves environment & sync time: $subtitle", subtitle.contains("synced 12m ago"))

        val botsComponents = source("ui/features/bots/BotsComponents.kt")
        val threadsComponents = source("ui/features/threads/ThreadsComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val libraryComponents = source("ui/features/library/LibraryComponents.kt")

        assertFalse("P1/PHIL-02: BotsComponents must not render 'Online' badge", botsComponents.contains("\"Online\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'Idle' badge", botsComponents.contains("\"Idle\""))
        assertFalse("P1/PHIL-02: BotsComponents must not render 'OK' badge", botsComponents.contains("\"OK\""))
        assertFalse("P1/PHIL-02: InboxComponents must not render 'Completed' badge", inboxComponents.contains("\"Completed\""))
        assertTrue("P1: Unread finished inbox row must emphasize title with SemiBold 600", inboxComponents.contains("isUnreadFinished") && inboxComponents.contains("FontWeight.SemiBold"))

        val threadsSectionComponents = source("ui/features/threads/ThreadsSectionComponents.kt")
        assertFalse("P1/PHIL-03: BotsComponents must not use green statusOnline", botsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsComponents must not use green statusOnline", threadsComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: ThreadsSectionComponents must not use green statusOnline", threadsSectionComponents.contains("statusOnline"))
        // TICKET-09 / pass-3 N2-08: RN Android thread rows are flat (no BorderStroke card, no MoreVert
        // overflow button) and gate the interactive PR control on navigator.canOpen.
        assertFalse("TICKET-09: ThreadsComponents must use flat rows, not bordered cards", threadsComponents.contains("BorderStroke"))
        assertFalse("TICKET-09: ThreadsComponents must not show fabricated MoreVert overflow button", threadsComponents.contains("MoreVert"))
        assertTrue(
            "pass-3 N2-08: ThreadsComponents must gate PR control on navigator.canOpen",
            threadsComponents.contains("navigator.canOpen("),
        )
        assertFalse("P1/PHIL-03: InboxComponents must not use green statusOnline", inboxComponents.contains("statusOnline"))
        assertFalse("P1/PHIL-03: LibraryComponents must not use green statusOnline", libraryComponents.contains("statusOnline"))
    }

    @Test
    fun p1_noNestedCardBordersOrTripleMarkedSelectionsAndAccessibilityIntact() {
        val libraryComponents = source("ui/features/library/LibraryComponents.kt")
        val inboxComponents = source("ui/features/inbox/InboxComponents.kt")
        val header = source("ui/workspace/WorkspaceTabHeader.kt")

        // ConnectedMachineRow: flat divider-separated row, no nested bordered Surface.
        val machineRowBlock = functionBody(libraryComponents, "private fun ConnectedMachineRow(")
        assertFalse("P1/PHIL-01: ConnectedMachineRow must not wrap each row in a nested Surface", machineRowBlock.contains("Surface("))

        // InboxItemCard commandPreview: recessed well without nested BorderStroke.
        val inboxCardBlock = functionBody(inboxComponents, "internal fun InboxItemCard(")
        val cmdIdx = inboxCardBlock.indexOf("commandPreview")
        assertTrue("expected commandPreview in InboxItemCard", cmdIdx >= 0)
        val cmdSection = inboxCardBlock.substring(cmdIdx, minOf(inboxCardBlock.length, cmdIdx + 500))
        assertFalse("P1/PHIL-01: commandPreview inside InboxItemCard must not add nested BorderStroke", cmdSection.contains("BorderStroke"))

        // Topbar icon buttons stay borderless with 48dp hit target and TalkBack contentDescription.
        assertFalse("DESIGN.md §3.4 NO 5: WorkspaceTabHeader icons stay borderless", header.contains(".border("))
        assertTrue("WorkspaceTabHeader keeps 48dp touch targets", header.contains("GoatTokens.MinTouchTarget"))
        assertTrue("WorkspaceTabHeader merges semantics with contentDescription", header.contains("mergeDescendants = true"))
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

    private fun functionBody(text: String, signature: String): String {
        val start = text.indexOf(signature)
        assertTrue("missing $signature", start >= 0)
        val next = Regex("""\n(@Composable|internal |private |@OptIn)""").find(text, start + signature.length)
        return text.substring(start, next?.range?.first ?: text.length)
    }
}
