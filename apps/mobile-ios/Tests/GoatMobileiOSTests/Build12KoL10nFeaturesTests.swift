import Foundation
import SwiftUI
import Testing
@testable import GoatMobileiOSCore

/// Focused Build 12 regression tests covering:
/// 1. High-visibility Korean L10n wiring across Features/{Library,Artifacts,PRs,Usage,Settings,Pairing}
/// 2. Proper task cancellation in UsageViewModel and PullRequestsView / PullRequestsViewModel
/// 3. Registration of the 5 missing `.settings*` routes so deep links & navigation never dead-end
@Suite("Build 12 Korean L10n, task cancellation & Settings routes")
struct Build12KoL10nFeaturesTests {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private static func readSource(_ relativePath: String) throws -> String {
        try String(
            contentsOf: mobileIOSRoot.appendingPathComponent(relativePath),
            encoding: .utf8
        )
    }

    // MARK: - Task 1: Korean L10n wiring across all 6 owned feature directories

    @Test func wiredFeatureLocalizationKeysResolveDistinctKoreanCopy() {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")

        let keys: [GoatL10nKey] = [
            // Library
            .libraryTitle,
            .libraryConnectedMachines,
            .libraryNoPairedMachines,
            .librarySwitchManage,
            .filesTitle,
            .memoryTitle,
            .memoryRefresh,
            .memorySearchPlaceholder,
            .actionPairMachine,
            // Artifacts
            .threadsPinned,
            .threadsPin,
            .threadsUnpin,
            .notesPreview,
            .genuiRestore,
            .commonAll,
            .actionRetry,
            .actionShare,
            .actionRefresh,
            .actionCopy,
            .actionSave,
            .actionCancel,
            .actionDelete,
            // PRs
            .prTitle,
            .prActions,
            .threadsLoadMore,
            .paletteHintProject,
            .paletteHintEnvironment,
            // Usage
            .usageTitle,
            .usageCost,
            .usageCacheRead,
            .usageCacheWrite,
            .usageCacheSavings,
            .usageCachedInput,
            .fleetTitle,
            .machinesAll,
            .commonOffline,
            .actionNewThread,
            .botsStatusRunning,
            // Settings
            .settingsAccount,
            .settingsAppearance,
            .settingsSignOut,
            .settingsThemeSystem,
            .settingsThemeLight,
            .settingsThemeDark,
            .threadsUnarchive,
            .botsShared,
            .actionSearch,
            // Pairing
            .machinesTitle,
            .machinesConnecting,
            .adaptiveScanQrCode,
            .pairingPasteLink,
            .pairingCheckingStatus,
            .pairingCancel,
            .pairingCodeLabel,
            .pairingRetryMigration,
            .paletteOpenSettings,
            .actionConnect,
            .actionBack,
            .actionClose,
        ]

        for key in keys {
            let koValue = GoatL10n.string(key, locale: ko)
            let enValue = GoatL10n.string(key, locale: en)
            #expect(!koValue.isEmpty, "Korean value for \(key.rawValue) must not be empty")
            #expect(koValue != key.rawValue, "Korean lookup for \(key.rawValue) must not return raw key")
            #expect(koValue != enValue, "Korean lookup for \(key.rawValue) must resolve Korean copy, got: \(koValue)")
        }

        // Verify formatted delete-versions confirmation string in both EN and KO (ArtifactViewerSheets).
        let enDelete = GoatL10n.format(.diagnosticsDeleteVersionsConfirm, locale: en, "Report", Int64(3))
        let koDelete = GoatL10n.format(.diagnosticsDeleteVersionsConfirm, locale: ko, "Report", Int64(3))
        #expect(enDelete == "Delete Report and its 3 versions?")
        #expect(koDelete.contains("Report") && koDelete.contains("3") && koDelete != enDelete)
    }

    @Test func libraryArtifactsPRsUsageSettingsAndPairingViewsWireLocaleAndL10nKeys() throws {
        // Library
        let libraryTab = try Self.readSource("Sources/Features/Library/Memory/LibraryTabView.swift")
        #expect(libraryTab.contains("@Environment(\\.locale)"))
        #expect(libraryTab.contains(".libraryTitle"))
        #expect(libraryTab.contains(".filesTitle"))
        #expect(libraryTab.contains(".memoryTitle"))
        #expect(libraryTab.contains(".actionPairMachine"))

        let libraryComponents = try Self.readSource("Sources/Features/Library/Memory/LibraryComponents.swift")
        #expect(libraryComponents.contains("@Environment(\\.locale)"))
        #expect(libraryComponents.contains(".libraryConnectedMachines"))
        #expect(libraryComponents.contains(".libraryNoPairedMachines"))
        #expect(libraryComponents.contains(".librarySwitchManage"))

        let hostMemory = try Self.readSource("Sources/Features/Library/Memory/HostMemoryBrowserView.swift")
        #expect(hostMemory.contains("@Environment(\\.locale)"))
        #expect(hostMemory.contains(".memoryRefresh"))
        #expect(hostMemory.contains(".actionRefresh"))
        #expect(hostMemory.contains(".actionRetry"))

        // Artifacts
        let artifactsBrowser = try Self.readSource("Sources/Features/Artifacts/ArtifactsBrowserView.swift")
        #expect(artifactsBrowser.contains("@Environment(\\.locale)"))
        #expect(artifactsBrowser.contains(".actionRetry"))
        #expect(artifactsBrowser.contains(".commonAll"))
        #expect(artifactsBrowser.contains(".threadsPinned"))

        let artifactViewer = try Self.readSource("Sources/Features/Artifacts/ArtifactViewerView.swift")
        #expect(artifactViewer.contains("@Environment(\\.locale)"))
        #expect(artifactViewer.contains(".threadsPin"))
        #expect(artifactViewer.contains(".threadsUnpin"))
        #expect(artifactViewer.contains(".notesPreview"))
        #expect(artifactViewer.contains(".actionShare"))

        let artifactSheets = try Self.readSource("Sources/Features/Artifacts/ArtifactViewerSheets.swift")
        #expect(artifactSheets.contains("@Environment(\\.locale)"))
        #expect(artifactSheets.contains(".actionRefresh"))
        #expect(artifactSheets.contains(".actionSave"))
        #expect(artifactSheets.contains(".actionDelete"))
        #expect(artifactSheets.contains(".genuiRestore"))

        // PRs
        let prsView = try Self.readSource("Sources/Features/PRs/PullRequestsView.swift")
        #expect(prsView.contains("@Environment(\\.locale)"))
        #expect(prsView.contains(".prTitle"))
        #expect(prsView.contains(".threadsLoadMore"))
        #expect(prsView.contains(".actionRetry"))
        #expect(prsView.contains(".actionCancel"))

        let prsFilters = try Self.readSource("Sources/Features/PRs/PullRequestsListFiltersView.swift")
        #expect(prsFilters.contains("@Environment(\\.locale)"))
        #expect(prsFilters.contains(".paletteHintProject"))
        #expect(prsFilters.contains(".actionSave"))
        #expect(prsFilters.contains(".actionCancel"))

        let prDetail = try Self.readSource("Sources/Features/PRs/PullRequestDetailView.swift")
        #expect(prDetail.contains("@Environment(\\.locale)"))
        #expect(prDetail.contains(".commonOffline"))
        #expect(prDetail.contains(".actionCancel"))
        #expect(prDetail.contains(".actionShare"))

        // Usage
        let usageScreen = try Self.readSource("Sources/Features/Usage/UsageScreenView.swift")
        #expect(usageScreen.contains("@Environment(\\.locale)"))
        #expect(usageScreen.contains(".usageTitle"))
        #expect(usageScreen.contains(".fleetTitle"))
        #expect(usageScreen.contains(".machinesAll"))
        #expect(usageScreen.contains(".commonOffline"))

        let usageTokens = try Self.readSource("Sources/Features/Usage/UsageTokensPane.swift")
        #expect(usageTokens.contains("@Environment(\\.locale)"))
        #expect(usageTokens.contains(".usageCost"))
        #expect(usageTokens.contains(".usageCacheSavings"))
        #expect(usageTokens.contains(".usageCachedInput"))

        let usageFleet = try Self.readSource("Sources/Features/Usage/UsageFleetPane.swift")
        #expect(usageFleet.contains("@Environment(\\.locale)"))
        #expect(usageFleet.contains(".actionNewThread"))
        #expect(usageFleet.contains(".botsStatusRunning"))
        #expect(usageFleet.contains(".machinesTitle"))

        let usageAccount = try Self.readSource("Sources/Features/Usage/UsageAccountPage.swift")
        #expect(usageAccount.contains("@Environment(\\.locale)"))
        #expect(usageAccount.contains(".settingsAccount"))

        // Settings
        let settingsDiagnostics = try Self.readSource("Sources/Features/Settings/Diagnostics/SettingsDiagnosticsPage.swift")
        #expect(settingsDiagnostics.contains("@Environment(\\.locale)"))
        #expect(settingsDiagnostics.contains(".prActions"))

        let settingsArchive = try Self.readSource("Sources/Features/Settings/Archive/SettingsArchivedThreadsPage.swift")
        #expect(settingsArchive.contains("@Environment(\\.locale)"))
        #expect(settingsArchive.contains(".threadsUnarchive"))
        #expect(settingsArchive.contains(".actionRetry"))

        let settingsAccount = try Self.readSource("Sources/Features/Settings/Account/SettingsAccountPage.swift")
        #expect(settingsAccount.contains("@Environment(\\.locale)"))
        #expect(settingsAccount.contains(".settingsAccount"))
        #expect(settingsAccount.contains(".settingsSignOut"))

        let settingsMemoryOverview = try Self.readSource("Sources/Features/Settings/Memory/SettingsMemoryOverviewTab.swift")
        #expect(settingsMemoryOverview.contains("@Environment(\\.locale)"))
        #expect(settingsMemoryOverview.contains(".memorySearchPlaceholder"))
        #expect(settingsMemoryOverview.contains(".botsShared"))

        let settingsBotPages = try Self.readSource("Sources/Features/Settings/Bot/SettingsBotSettingsPages.swift")
        #expect(settingsBotPages.contains("@Environment(\\.locale)"))
        #expect(settingsBotPages.contains(".actionRetry"))
        #expect(settingsBotPages.contains(".commonOffline"))

        // Pairing
        let pairingScan = try Self.readSource("Sources/Features/Pairing/PairingScanCard.swift")
        #expect(pairingScan.contains("@Environment(\\.locale)"))
        #expect(pairingScan.contains(".adaptiveScanQrCode"))
        #expect(pairingScan.contains(".pairingPasteLink"))
        #expect(pairingScan.contains(".paletteOpenSettings"))

        let pairingCard = try Self.readSource("Sources/Features/Pairing/PairingViewCard.swift")
        #expect(pairingCard.contains("@Environment(\\.locale)"))
        #expect(pairingCard.contains(".pairingCheckingStatus"))
        #expect(pairingCard.contains(".pairingCancel"))

        let fleetSheet = try Self.readSource("Sources/Features/Pairing/FleetSwitcherSheetView.swift")
        #expect(fleetSheet.contains("@Environment(\\.locale)"))
        #expect(fleetSheet.contains(".machinesTitle"))
        #expect(fleetSheet.contains(".actionPairMachine"))

        let pairingManual = try Self.readSource("Sources/Features/Pairing/PairingManualSection.swift")
        #expect(pairingManual.contains("@Environment(\\.locale)"))
        #expect(pairingManual.contains(".pairingCodeLabel"))
        #expect(pairingManual.contains(".actionConnect"))

        let cutoverBanner = try Self.readSource("Sources/Features/Pairing/KeychainCutoverMigrationBanner.swift")
        #expect(cutoverBanner.contains("@Environment(\\.locale)"))
        #expect(cutoverBanner.contains(".pairingRetryMigration"))
    }

    // MARK: - Task 2: Task cancellation in UsageViewModel and PullRequestsView / PullRequestsViewModel

    private final class CancellableUsageService: UsageServiceProtocol, @unchecked Sendable {
        private let lock = NSLock()
        private var continuations: [CheckedContinuation<UsageSnapshot, any Error>] = []
        private var cancelledCalls = 0
        private var startedCalls = 0

        var startedCount: Int { lock.withLock { startedCalls } }
        var cancelledCount: Int { lock.withLock { cancelledCalls } }

        func loadUsage(window: UsageWindow) async throws -> UsageSnapshot {
            try await loadUsage(window: window, forceRefresh: false)
        }

        func loadUsage(window: UsageWindow, forceRefresh: Bool) async throws -> UsageSnapshot {
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { cont in
                    lock.withLock {
                        startedCalls += 1
                        continuations.append(cont)
                    }
                }
            } onCancel: {
                let pending: [CheckedContinuation<UsageSnapshot, any Error>] = lock.withLock {
                    cancelledCalls += 1
                    let out = continuations
                    continuations.removeAll()
                    return out
                }
                for cont in pending {
                    cont.resume(throwing: CancellationError())
                }
            }
        }

        func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome {
            .nothingToReset
        }

        func resumeAll(with snapshot: UsageSnapshot) {
            let pending: [CheckedContinuation<UsageSnapshot, any Error>] = lock.withLock {
                let out = continuations
                continuations.removeAll()
                return out
            }
            for cont in pending {
                cont.resume(returning: snapshot)
            }
        }
    }

    @Test @MainActor func usageViewModelSelectRangeCancelsSupersededTaskAndIgnoresCancellationError() async {
        let service = CancellableUsageService()
        let vm = UsageViewModel(service: service)

        let firstTask = vm.selectRange(.thirtyDays)
        for _ in 0..<100 where service.startedCount < 1 {
            await Task.yield()
        }
        #expect(service.startedCount == 1)

        // Rapidly selecting a newer range must cancel the superseded range load task.
        let secondTask = vm.selectRange(.all)
        for _ in 0..<100 where service.startedCount < 2 {
            await Task.yield()
        }
        #expect(firstTask?.isCancelled == true)
        #expect(service.cancelledCount >= 1)

        // Explicit cancellation on disappear must cancel the active task without setting loadError.
        vm.cancelPendingLoad()
        #expect(secondTask?.isCancelled == true)
        await firstTask?.value
        await secondTask?.value
        #expect(vm.loadError == nil)
        #expect(vm.isLoading == false)
    }

    @Test @MainActor func usageViewModelCancelledQueuedSelectRangeNeverClobbersImmediateRefresh() async {
        let service = CancellableUsageService()
        let vm = UsageViewModel(service: service)
        let freshEnv = UsageEnvironmentRecord(
            id: "env-fresh",
            label: "Mac Studio",
            enabled: true,
            connected: true
        )
        let freshSnapshot = UsageSnapshot(environments: [freshEnv])

        // Queue selectRange(.thirtyDays) WITHOUT yielding so its Task has not started yet,
        // then synchronously enter refresh() on @MainActor so it cancels the queued task
        // before suspending at service.loadUsage.
        let queuedTask = vm.selectRange(.thirtyDays)
        let resolver = Task {
            for _ in 0..<100 where service.startedCount < 1 {
                await Task.yield()
            }
            // Yield so the cancelled queuedTask runs its @MainActor turn while refresh() is suspended.
            await queuedTask?.value
            service.resumeAll(with: freshSnapshot)
        }

        await vm.refresh()
        await resolver.value

        // Only refresh() should have started loadUsage; the cancelled queued selectRange must bail out early.
        #expect(queuedTask?.isCancelled == true)
        #expect(service.startedCount == 1)
        #expect(vm.snapshot.environments.map(\.id) == ["env-fresh"])
        #expect(vm.isRefreshing == false)
        #expect(vm.isLoading == false)
        #expect(vm.loadError == nil)
    }

    @Test func pullRequestsViewTracksAndCancelsOnChangeReloadTasks() throws {
        let source = try Self.readSource("Sources/Features/PRs/PullRequestsView.swift")
        #expect(!source.contains("Task { await viewModel.load(refresh: false) }"),
                "PullRequestsView must not fire untracked Task { await viewModel.load(refresh: false) } in .onChange")
        #expect(source.contains("cancelPendingLoad"))
        #expect(source.contains(".onDisappear"))
    }

    @Test @MainActor func pullRequestsViewModelScheduleLoadCancelsSupersededTaskCleanly() async {
        let vm = PullRequestsViewModel(client: PreviewGoatCoreClient())
        let first = vm.scheduleLoad(refresh: false)
        let second = vm.scheduleLoad(refresh: false)
        #expect(first.isCancelled == true)
        vm.cancelPendingLoad()
        #expect(second.isCancelled == true)
        await first.value
        await second.value
        if case .failed = vm.loadState {
            Issue.record("Cancelled scheduled load must not transition PullRequestsViewModel into .failed")
        }
    }

    @Test @MainActor func pullRequestsViewModelCancelledQueuedScheduleLoadNeverClobbersPullToRefresh() async {
        let vm = PullRequestsViewModel(client: PreviewGoatCoreClient())
        // Queue a scheduled load without yielding, then immediately invoke pullToRefresh().
        let queued = vm.scheduleLoad(refresh: false)
        await vm.pullToRefresh()
        await queued.value

        #expect(queued.isCancelled == true)
        #expect(vm.hasLoadedOnce == true)
        #expect(vm.loadState == .loaded)
        #expect(vm.isRefreshing == false)
    }

    // MARK: - Task 3: Register the 5 missing .settings* routes so deep links & navigation never dead-end

    @Test @MainActor func allFivePreviouslyMissingSettingsRoutesAreRegisteredAndDeepLinkable() throws {
        let destinations = SettingsPageDestinations.live(SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [SettingsMachineRecord(id: "m1", label: "Studio", status: .online)] }
        ))

        let fiveRoutes: [SettingsRouteName] = [
            .settingsNavigation,
            .settingsEnvironmentNewThreads,
            .settingsEnvironmentSourceControl,
            .settingsEnvironmentAgentBehavior,
            .settingsEnvironmentMaintenance,
        ]

        for routeName in fiveRoutes {
            #expect(destinations.canOpen(routeName), "\(routeName.rawValue) must be registered in SettingsPageDestinations.live")
            let page = destinations.page(for: SettingsRouteRequest(routeName), onOpen: { _ in })
            #expect(page != nil, "\(routeName.rawValue) must produce a non-nil destination view")
        }

        // Verify full app navigator & deep link resolution never dead-end.
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        let deepLinks: [(url: String, expected: GoatRouteName)] = [
            ("goat://settings/navigation-tabs", .settingsNavigation),
            ("goat://settings/new-threads", .settingsEnvironmentNewThreads),
            ("goat://settings/source-control", .settingsEnvironmentSourceControl),
            ("goat://settings/agent-behavior", .settingsEnvironmentAgentBehavior),
            ("goat://settings/maintenance", .settingsEnvironmentMaintenance),
        ]

        for item in deepLinks {
            #expect(navigator.canOpen(item.expected), "Navigator must open \(item.expected.rawValue)")
            let url = try #require(URL(string: item.url))
            let target = try #require(GoatDeepLink.parse(url))
            let opened = navigator.open(target)
            #expect(opened, "Deep link \(item.url) must open \(item.expected.rawValue)")
            #expect(navigator.path.last?.name == item.expected,
                    "Deep link \(item.url) must navigate to \(item.expected.rawValue)")
        }
    }
}
