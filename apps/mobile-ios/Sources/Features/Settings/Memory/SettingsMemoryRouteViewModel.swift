import Foundation
import Observation

/// Route selection follows apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:145-475
/// and SettingsMemoryRouteScreen.logic.ts:25-46 in that directory.
@Observable @MainActor
public final class SettingsMemoryRouteViewModel {
    public enum State: Equatable {
        case chooser, invalidLink, offline, loading, connected, legacyConnected, unsupported, noPermission, failure
    }
    public enum HostKind: Equatable, Sendable { case goat2, legacy }
    public enum Tab: String, CaseIterable, Identifiable { case overview = "Overview", history = "History", configure = "Configure"; public var id: String { rawValue }
        var title: String {
            switch self {
            case .overview: GoatL10n.sourceText("Overview")
            case .history: GoatL10n.sourceText("History")
            case .configure: GoatL10n.sourceText("Configure")
            }
        }
    }

    public internal(set) var state: State
    public internal(set) var hostKind: HostKind?
    public internal(set) var accessSnapshot: GoatCoreLegacyMemoryAccessSnapshot?
    public internal(set) var legacy: SettingsMemoryLegacyViewModel?
    public internal(set) var snapshot: GoatCoreMemorySnapshot?
    public internal(set) var liveStatus: GoatCoreMemoryLiveStatus?
    public internal(set) var errorMessage: String?
    public private(set) var chooserMachines: [SettingsMachineRecord] = []
    public var selectedTab: Tab = .overview
    public private(set) var machines: [SettingsMachineRecord]
    public let params: [String: String]
    public let environmentID: String?
    public private(set) var v2: SettingsMemoryV2ViewModel!
    public let undoCoordinator: SettingsMemoryUndoCoordinator
    public private(set) var offlineQueuedUndo: SettingsMemoryQueuedUndo?
    public private(set) var offlineUndoBusy: Bool = false
    public private(set) var offlineUndoCancelError: Bool = false

    let client: any GoatCoreClientProtocol
    private let undoQueue: SettingsMemoryUndoQueue
    var baseV2Snapshot: SettingsMemoryV2Snapshot?
    var liveSettingsState: GoatCoreMemorySettingsState?
    var settingsFeedFailed: Bool = false
    var dreamProviders: [SettingsMemoryV2DreamProviderItem]?
    var settingsBusy: Bool = false
    var connectionGeneration: Int = 0
    private var wasGoat2Host: Bool = false
    @ObservationIgnored private var accessTask: Task<Void, Never>?
    @ObservationIgnored private var legacyLoadTask: Task<Void, Never>?
    @ObservationIgnored var updatesTask: Task<Void, Never>?
    @ObservationIgnored var settingsTask: Task<Void, Never>?
    @ObservationIgnored var dreamProvidersTask: Task<Void, Never>?
    @ObservationIgnored private var leaveUndoScreen: (@MainActor () -> Void)?
    @ObservationIgnored private var unsubscribeOfflineUndo: (@MainActor () -> Void)?

    deinit {
        accessTask?.cancel()
        legacyLoadTask?.cancel()
        updatesTask?.cancel()
        settingsTask?.cancel()
        dreamProvidersTask?.cancel()
    }

    public init(
        params: [String: String],
        machines: [SettingsMachineRecord],
        client: any GoatCoreClientProtocol,
        undoQueue: SettingsMemoryUndoQueue = .shared
    ) {
        self.params = params
        self.machines = machines
        self.environmentID = params["environmentId"]
        self.client = client
        self.undoQueue = undoQueue
        self.undoCoordinator = SettingsMemoryUndoCoordinator(undoQueue: undoQueue)
        if !SettingsMemoryDestination.isValid(params) { state = .invalidLink }
        else if params["environmentId"] == nil { state = .chooser }
        else if !machines.contains(where: { $0.id == params["environmentId"] && $0.isOnline }) { state = .offline }
        else { state = .loading }

        self.v2 = SettingsMemoryV2ViewModel(
            environmentID: params["environmentId"] ?? "",
            deviceLabel: machines.first(where: { $0.id == params["environmentId"] })?.label ?? params["environmentId"] ?? "",
            online: state == .connected,
            undoQueue: undoQueue,
            onSelectTab: { [weak self] tab in self?.selectedTab = tab }
        )
        self.refreshOfflineQueuedUndo()
        self.unsubscribeOfflineUndo = undoQueue.subscribe { [weak self] in
            self?.refreshOfflineQueuedUndo()
        }
    }

    public var interruptedUndoAlert: SettingsMemoryUndoAlert? { undoCoordinator.alert }

    public func dismissInterruptedUndoAlert() {
        undoCoordinator.dismissAlert()
    }

    private func refreshOfflineQueuedUndo() {
        guard let environmentID, let queued = undoQueue.read(), queued.environmentID == environmentID else {
            offlineQueuedUndo = nil
            return
        }
        offlineQueuedUndo = queued
    }

    /// SettingsMemoryRouteScreen.tsx:280-288: cancel a queued restore while offline before snapshot loads.
    public func cancelOfflineQueuedUndo() {
        guard undoQueue.claim() else { return }
        offlineUndoBusy = true
        offlineUndoCancelError = false
        defer {
            offlineUndoBusy = false
            undoQueue.release()
        }
        do {
            try undoQueue.clear()
            offlineQueuedUndo = nil
        } catch {
            offlineUndoCancelError = true
        }
    }

    public var deviceLabel: String {
        machines.first(where: { $0.id == environmentID })?.label ?? environmentID ?? ""
    }

    /// apps/mobile/src/features/settings/MemoryV2Screen.tsx:952-972 shows only its banner while offline.
    public var showsTabs: Bool { state == .connected && errorMessage == nil }
    /// A known GOAT 2 snapshot uses the offline banner, not legacy connection links.
    public var showsOfflineConnectionActions: Bool { state == .offline && !(wasGoat2Host && snapshot != nil) }

    /// Active legacy edit or create editor gated on browser read access.
    public var activeLegacyEditor: SettingsMemoryEditorViewModel? {
        guard let legacy, legacy.showsBrowser else { return nil }
        return legacy.presentedDetail?.activeEditor ?? legacy.creatingEditor
    }

    /// MemoryEditor.tsx:160-200: route sheet dismissal through RN's guarded close instead of discarding unsaved text.
    @discardableResult
    public func requestDismissLegacyEditor() -> SettingsMemoryEditorViewModel.CloseOutcome? {
        activeLegacyEditor?.guardedClose()
    }

    public func load() async {
        // InterruptedMemoryUndoNotice.tsx:16-22: consume any interrupted restore notice from a prior launch.
        undoCoordinator.checkInterrupted()
        refreshOfflineQueuedUndo()
        if state == .chooser {
            do {
                let reachable = try await client.loadMemoryReachability()
                chooserMachines = machines.filter { reachable[$0.id] == true }
                errorMessage = nil
            } catch {
                errorMessage = error.localizedDescription
            }
            return
        }
        // The open screen owns its queued restore even while its computer is offline, so the app-scope worker
        // never starts a second write for the same entry when the computer reconnects.
        if let environmentID, leaveUndoScreen == nil,
           state == .offline || state == .loading || state == .failure || state == .unsupported || state == .noPermission {
            leaveUndoScreen = undoQueue.enterScreen(environmentID: environmentID)
        }
        guard let environmentID,
              state == .loading || state == .failure || state == .unsupported || state == .noPermission else { return }
        cancelSubscriptions()
        legacy?.stop()
        legacy = nil
        connectionGeneration += 1
        let gen = connectionGeneration
        liveSettingsState = nil
        settingsFeedFailed = false
        dreamProviders = nil
        settingsBusy = false
        state = .loading
        errorMessage = nil
        do {
            let accessStream = try await client.subscribeLegacyMemoryAccess(environmentID: environmentID)
            try Task.checkCancellation()
            await withCheckedContinuation { continuation in
                accessTask = Task { [weak self] in
                    var responded = false
                    do {
                        for try await access in accessStream {
                            guard !Task.isCancelled, let self, gen == self.connectionGeneration else { break }
                            await self.applyAccess(access, environmentID: environmentID, generation: gen)
                            if !responded {
                                responded = true
                                continuation.resume()
                            }
                        }
                        if !Task.isCancelled, let self, gen == self.connectionGeneration {
                            if !responded {
                                self.errorMessage = GoatL10n.sourceText("Memory access ended before the host responded.")
                                self.state = .failure
                            } else if self.hostKind == .legacy {
                                self.accessSnapshot = nil
                                self.legacy?.stop()
                                self.legacy = nil
                                self.state = .noPermission
                            }
                        }
                        if !responded { continuation.resume() }
                    } catch {
                        if !Task.isCancelled, let self, gen == self.connectionGeneration {
                            self.errorMessage = error.localizedDescription
                            if self.hostKind == .legacy || self.snapshot == nil {
                                self.legacyLoadTask?.cancel()
                                self.legacyLoadTask = nil
                                self.legacy?.stop()
                                self.legacy = nil
                                self.state = .failure
                            }
                        }
                        if !responded { continuation.resume() }
                    }
                }
            }
            if let loadTask = legacyLoadTask {
                await loadTask.value
            }
        } catch is CancellationError {
            state = .loading
        } catch {
            errorMessage = error.localizedDescription
            state = .failure
        }
    }

    /// SettingsMemoryRouteScreen.tsx:240-272: branch by host type, legacy protocol support, and permissions.
    private func applyAccess(_ access: GoatCoreLegacyMemoryAccessSnapshot, environmentID: String, generation: Int) async {
        guard !Task.isCancelled, generation == connectionGeneration else { return }
        accessSnapshot = access
        if access.isGoat2Pen {
            let alreadyConnected = (hostKind == .goat2 && updatesTask != nil)
            hostKind = .goat2
            wasGoat2Host = true
            legacyLoadTask?.cancel()
            legacyLoadTask = nil
            legacy?.stop()
            legacy = nil
            if !alreadyConnected {
                await startGoat2Flow(environmentID: environmentID, generation: generation)
            }
            return
        }
        hostKind = .legacy
        updatesTask?.cancel()
        updatesTask = nil
        settingsTask?.cancel()
        settingsTask = nil
        dreamProvidersTask?.cancel()
        dreamProvidersTask = nil
        let supported: Bool
        do {
            let reachable = try await client.loadMemoryReachability()
            supported = reachable[environmentID] == true
        } catch is CancellationError {
            return
        } catch {
            guard generation == connectionGeneration else { return }
            legacyLoadTask?.cancel()
            legacyLoadTask = nil
            legacy?.stop()
            legacy = nil
            errorMessage = error.localizedDescription
            state = .failure
            return
        }
        guard !Task.isCancelled, generation == connectionGeneration else { return }
        guard supported else {
            legacyLoadTask?.cancel()
            legacyLoadTask = nil
            legacy?.stop()
            legacy = nil
            state = .unsupported
            return
        }
        let permissions = SettingsMemoryPermissions(snapshot: access)
        guard permissions.canRead || permissions.canAdminister || permissions.canWrite else {
            legacyLoadTask?.cancel()
            legacyLoadTask = nil
            legacy?.stop()
            legacy = nil
            state = .noPermission
            return
        }
        // SettingsMemoryRouteScreen.tsx:260-271 keys the connected view on permissions: when read access comes back
        // (or is granted for the first time) the page mounts fresh and loads status and the browser again.
        if let existing = legacy, existing.permissions.canRead || !permissions.canRead {
            state = .legacyConnected
            existing.applyPermissionsSynchronously(permissions)
            if !existing.permissions.canRead {
                legacyLoadTask?.cancel()
                legacyLoadTask = nil
            } else if existing.showsBrowser && existing.page == nil {
                legacyLoadTask?.cancel()
                legacyLoadTask = Task { [weak self, weak existing] in
                    guard let self, let existing, !Task.isCancelled,
                          generation == self.connectionGeneration, self.legacy === existing else { return }
                    await existing.prepareBrowser()
                }
            }
        } else {
            legacy?.stop()
            let legacyVM = SettingsMemoryLegacyViewModel(
                environmentID: environmentID,
                deviceLabel: deviceLabel,
                params: params,
                permissions: permissions,
                machines: machines,
                client: client
            )
            legacy = legacyVM
            state = .legacyConnected
            // Run legacy load in an independent task so accessStream immediately consumes
            // subsequent permission updates without waiting for status/page/settings RPCs.
            legacyLoadTask?.cancel()
            legacyLoadTask = Task { [weak self, weak legacyVM] in
                guard let self, let legacyVM, !Task.isCancelled,
                      generation == self.connectionGeneration, self.legacy === legacyVM else { return }
                await legacyVM.load()
            }
        }
    }

    private func cancelSubscriptions() {
        accessTask?.cancel()
        accessTask = nil
        legacyLoadTask?.cancel()
        legacyLoadTask = nil
        updatesTask?.cancel()
        updatesTask = nil
        settingsTask?.cancel()
        settingsTask = nil
        dreamProvidersTask?.cancel()
        dreamProvidersTask = nil
    }

    /// SettingsMemoryRouteScreen.tsx:245-258 retains a GOAT 2 snapshot across disconnects.
    public func updateMachines(_ updated: [SettingsMachineRecord]) async {
        guard machines != updated else { return }
        machines = updated
        if state == .chooser { await load(); return }
        guard state != .invalidLink, let environmentID else { return }
        let online = updated.contains { $0.id == environmentID && $0.isOnline }
        if !online {
            cancelSubscriptions()
            legacy?.stop()
            legacy = nil
            errorMessage = nil
            state = .offline
            if wasGoat2Host { await syncV2() }
        } else if state == .offline {
            state = .loading
            await load()
        }
    }

    public func stop() {
        cancelSubscriptions()
        legacy?.stop()
        leaveUndoScreen?()
        leaveUndoScreen = nil
        unsubscribeOfflineUndo?()
        unsubscribeOfflineUndo = nil
        v2.detachUndoSubscription()
        if state == .connected || state == .legacyConnected { state = .loading }
    }
}
