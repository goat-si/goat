import Foundation
import Observation

/// Route selection follows apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:145-475
/// and SettingsMemoryRouteScreen.logic.ts:25-46 in that directory.
@Observable @MainActor
public final class SettingsMemoryRouteViewModel {
    public enum State: Equatable { case chooser, invalidLink, offline, loading, connected, failure }
    public enum Tab: String, CaseIterable, Identifiable { case overview = "Overview", history = "History", configure = "Configure"; public var id: String { rawValue } }

    public private(set) var state: State
    public private(set) var snapshot: GoatCoreMemorySnapshot?
    public private(set) var liveStatus: GoatCoreMemoryLiveStatus?
    public private(set) var errorMessage: String?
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

    private let client: any GoatCoreClientProtocol
    private let undoQueue: SettingsMemoryUndoQueue
    private var baseV2Snapshot: SettingsMemoryV2Snapshot?
    private var liveSettingsState: GoatCoreMemorySettingsState?
    private var settingsFeedFailed: Bool = false
    private var dreamProviders: [SettingsMemoryV2DreamProviderItem]?
    private var settingsBusy: Bool = false
    private var connectionGeneration: Int = 0
    @ObservationIgnored private var updatesTask: Task<Void, Never>?
    @ObservationIgnored private var settingsTask: Task<Void, Never>?
    @ObservationIgnored private var dreamProvidersTask: Task<Void, Never>?
    @ObservationIgnored private var leaveUndoScreen: (@MainActor () -> Void)?
    @ObservationIgnored private var unsubscribeOfflineUndo: (@MainActor () -> Void)?

    deinit {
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
    public var showsOfflineConnectionActions: Bool { state == .offline && snapshot == nil }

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
        guard let environmentID, state == .loading || state == .failure else { return }
        if leaveUndoScreen == nil {
            leaveUndoScreen = undoQueue.enterScreen(environmentID: environmentID)
        }
        updatesTask?.cancel()
        settingsTask?.cancel()
        dreamProvidersTask?.cancel()
        connectionGeneration += 1
        let gen = connectionGeneration
        liveSettingsState = nil
        settingsFeedFailed = false
        dreamProviders = nil
        settingsBusy = false
        state = .loading
        errorMessage = nil
        do {
            let stream = try await client.subscribeMemoryStatus(environmentID: environmentID)
            try Task.checkCancellation()
            await withCheckedContinuation { continuation in
                updatesTask = Task { [weak self] in
                    var responded = false
                    do {
                        for try await status in stream {
                            guard !Task.isCancelled, let self, gen == self.connectionGeneration else { break }
                            try await self.refresh(environmentID: environmentID, status: status)
                            self.state = .connected
                            await self.syncV2()
                            if !responded {
                                responded = true
                                self.startSettingsFeed(environmentID: environmentID, generation: gen)
                                continuation.resume()
                            }
                        }
                        if !responded {
                            if !Task.isCancelled {
                                self?.errorMessage = "Memory status ended before the host responded."
                                self?.state = .failure
                            }
                            continuation.resume()
                        }
                    } catch {
                        if !Task.isCancelled {
                            self?.errorMessage = error.localizedDescription
                            if self?.snapshot == nil { self?.state = .failure }
                            await self?.syncV2()
                        }
                        if !responded { continuation.resume() }
                    }
                }
            }
        } catch is CancellationError {
            state = .loading
        } catch {
            errorMessage = error.localizedDescription
            state = .failure
        }
    }

    /// SettingsMemoryRouteScreen.tsx:345-368 & useGoat2MemorySettings.ts:62-97:
    /// dream providers and the settings feed load independently without blocking the first memory snapshot.
    private func startSettingsFeed(environmentID: String, generation: Int) {
        settingsTask?.cancel()
        dreamProvidersTask?.cancel()
        dreamProvidersTask = Task { [weak self] in
            guard let self else { return }
            do {
                let providers = try await self.client.loadMemoryDreamProviders(environmentID: environmentID)
                guard !Task.isCancelled, generation == self.connectionGeneration else { return }
                self.dreamProviders = providers.map {
                    SettingsMemoryV2DreamProviderItem(instanceID: $0.instanceId, name: $0.name, canAuthorize: $0.canAuthorize)
                }
                await self.syncV2()
            } catch {
                guard !Task.isCancelled, generation == self.connectionGeneration else { return }
                self.dreamProviders = nil
                await self.syncV2()
            }
        }

        settingsTask = Task { [weak self] in
            guard let self else { return }
            var received = false
            do {
                let settingsStream = try await self.client.subscribeMemorySettings(environmentID: environmentID)
                for try await value in settingsStream {
                    guard !Task.isCancelled, generation == self.connectionGeneration else { break }
                    received = true
                    self.liveSettingsState = value
                    self.settingsFeedFailed = false
                    await self.syncV2()
                }
                if !received, !Task.isCancelled, generation == self.connectionGeneration {
                    self.settingsFeedFailed = true
                    await self.syncV2()
                }
            } catch {
                if !Task.isCancelled, generation == self.connectionGeneration {
                    self.settingsFeedFailed = true
                    await self.syncV2()
                }
            }
        }
    }

    private func fetchExternalSources(environmentID: String) async -> GoatCoreMemoryExternalSources? {
        try? await client.loadMemoryExternalSources(environmentID: environmentID)
    }

    private func refresh(environmentID: String, status: GoatCoreMemoryLiveStatus) async throws {
        async let filesTask = client.listMemoryFiles(environmentID: environmentID, includeConflicts: true)
        async let runsTask = client.listMemoryHistoryRuns(environmentID: environmentID, limit: 100)
        async let promptTask = client.loadMemoryEffectivePrompt(environmentID: environmentID)
        async let externalTask = fetchExternalSources(environmentID: environmentID)
        let files = try await filesTask
        let runs = try await runsTask
        let prompt = try await promptTask
        let external = await externalTask
        try Task.checkCancellation()
        liveStatus = status
        snapshot = GoatCoreMemorySnapshot(status: nil, files: files, available: true)
        baseV2Snapshot = SettingsMemoryV2Builder.buildSnapshot(
            deviceLabel: deviceLabel,
            status: status,
            files: files,
            historyRuns: runs,
            prompt: prompt,
            externalSources: external
        )
        errorMessage = nil
    }

    private var isLiveOnline: Bool { state == .connected && errorMessage == nil }

    private var isSettingsWritable: Bool {
        isLiveOnline && !settingsFeedFailed && liveSettingsState?.state == "writable"
    }

    private var settingsAccess: SettingsMemoryV2SettingsAccess {
        // useGoat2MemorySettings.ts:103-114
        let reason: String?
        if !isLiveOnline {
            reason = "Reconnect this environment to change memory settings."
        } else if settingsFeedFailed {
            reason = "Memory settings could not be loaded from \(deviceLabel)."
        } else if let current = liveSettingsState {
            switch current.state {
            case "outdated":
                reason = "Update GOAT on \(deviceLabel) to change these settings from your phone."
            case "no_permission":
                reason = "This phone is not allowed to change settings on \(deviceLabel)."
            default:
                reason = nil
            }
        } else {
            reason = "Loading memory settings from \(deviceLabel)…"
        }
        return SettingsMemoryV2SettingsAccess(busy: settingsBusy, unavailableReason: reason)
    }

    private func saveSettingsPatch(_ patch: GoatCoreMemorySettingsPatch) async throws {
        guard let environmentID, isSettingsWritable else {
            throw GoatCoreError.rpcFailure(message: "Reconnect this environment to change memory settings.")
        }
        guard !settingsBusy else {
            throw GoatCoreError.rpcFailure(message: "Another memory setting is still saving.")
        }
        let gen = connectionGeneration
        settingsBusy = true
        await syncV2()
        do {
            try await client.updateMemorySettings(environmentID: environmentID, patch: patch)
            if gen == connectionGeneration {
                settingsBusy = false
            } else {
                throw GoatCoreError.rpcFailure(message: "The connection changed before \(deviceLabel) confirmed the change.")
            }
            if let current = liveSettingsState {
                let old = current.settings
                liveSettingsState = GoatCoreMemorySettingsState(
                    state: current.state,
                    settings: GoatCoreMemorySettings(
                        memoryEnabled: patch.memoryEnabled ?? old.memoryEnabled,
                        episodicRetention: patch.memoryEpisodicRetention ?? old.episodicRetention,
                        dreamEnabled: patch.memoryDreamEnabled ?? old.dreamEnabled,
                        dreamRequireL1Approval: patch.memoryDreamRequireL1Approval ?? old.dreamRequireL1Approval,
                        dreamAuthorizedProviders: patch.memoryDreamAuthorizedProviders ?? old.dreamAuthorizedProviders
                    )
                )
            }
            await syncV2()
        } catch {
            if gen == connectionGeneration {
                settingsBusy = false
                await syncV2()
            }
            throw error
        }
    }

    private func buildActions() -> SettingsMemoryV2Actions {
        guard let environmentID, isLiveOnline else { return SettingsMemoryV2Actions() }
        var actions = SettingsMemoryV2Actions(
            onResetBotMemory: { [weak self] botID in
                guard let self else { return }
                _ = try await self.client.resetBotMemory(environmentID: environmentID, botID: botID)
            },
            onRemoveFile: { [weak self] path in
                guard let self else { throw GoatCoreError.rpcFailure(message: "Connection closed.") }
                // Goat2Memory.ts:20-24
                let doc = try await self.client.readMemoryFile(environmentID: environmentID, path: path, includeHistory: false)
                _ = try await self.client.removeMemoryFile(environmentID: environmentID, path: path, baseRevision: doc.revision)
                return doc.content
            },
            onUndoRemove: { [weak self] path, content in
                guard let self else { throw GoatCoreError.rpcFailure(message: "Connection closed.") }
                // Goat2Memory.ts:26-33
                do {
                    _ = try await self.client.writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: "")
                    if let status = self.liveStatus {
                        try? await self.refresh(environmentID: environmentID, status: status)
                        await self.syncV2()
                    }
                    return .restored
                } catch let core as GoatCoreError {
                    if case .rpcFailure(let msg) = core, msg.localizedCaseInsensitiveContains("conflict") {
                        return .conflict
                    }
                    throw core
                }
            },
            onPermanentForgetFile: { [weak self] path in
                guard let self else { return }
                _ = try await self.client.forgetMemoryFile(environmentID: environmentID, path: path)
            },
            onLoadFileHistory: { [weak self] path in
                guard let self, let file = self.v2.snapshot?.files.first(where: { $0.path == path }) else {
                    throw GoatCoreError.rpcFailure(message: "Memory file not found: \(path)")
                }
                let doc = try await self.client.readMemoryFile(environmentID: environmentID, path: path, includeHistory: true)
                return SettingsMemoryV2Builder.withHistory(file, document: doc)
            },
            onSearch: { [weak self] query in
                guard let self else { throw GoatCoreError.rpcFailure(message: "Connection closed.") }
                let result = try await self.client.searchMemory(environmentID: environmentID, query: query)
                return SettingsMemoryV2SearchResponse(
                    hits: result.hits.map { SettingsMemoryV2SearchHit(path: $0.path, line: $0.line, endLine: $0.endLine, excerpt: $0.excerpt) },
                    incomplete: result.incomplete
                )
            }
        )
        if isSettingsWritable {
            actions.onToggleMemory = { [weak self] enabled in
                try await self?.saveSettingsPatch(.init(memoryEnabled: enabled))
            }
            actions.onChangeRetention = { [weak self] retention in
                try await self?.saveSettingsPatch(.init(memoryEpisodicRetention: retention))
            }
            actions.onToggleL1Approval = { [weak self] require in
                try await self?.saveSettingsPatch(.init(memoryDreamRequireL1Approval: require))
            }
            actions.onToggleDreamEnabled = { [weak self] enabled in
                try await self?.saveSettingsPatch(.init(memoryDreamEnabled: enabled))
            }
        }
        return actions
    }

    private func buildDreamConsent() -> SettingsMemoryV2DreamConsent? {
        guard let current = liveSettingsState else { return nil }
        let onSet: (@MainActor (String, Bool) async throws -> Void)?
        if isSettingsWritable {
            onSet = { [weak self] instanceID, allowed in
                guard let self else { return }
                let latest = self.liveSettingsState?.settings.dreamAuthorizedProviders ?? current.settings.dreamAuthorizedProviders
                let next: [String]
                if allowed {
                    next = latest.contains(instanceID) ? latest : latest + [instanceID]
                } else {
                    next = latest.filter { $0 != instanceID }
                }
                try await self.saveSettingsPatch(.init(memoryDreamAuthorizedProviders: next))
            }
        } else {
            onSet = nil
        }
        return SettingsMemoryV2DreamConsent(
            providers: dreamProviders,
            authorized: current.settings.dreamAuthorizedProviders,
            onSetConsent: onSet
        )
    }

    private func syncV2() async {
        let merged = baseV2Snapshot.map { base in
            liveSettingsState.map { base.applying(liveSettings: $0.settings) } ?? base
        }
        await v2.applyUpdate(
            snapshot: merged,
            deviceLabel: deviceLabel,
            online: isLiveOnline,
            actions: buildActions(),
            dreamConsent: buildDreamConsent(),
            settingsAccess: settingsAccess
        )
    }

    /// SettingsMemoryRouteScreen.tsx:245-258 retains a GOAT 2 snapshot across disconnects.
    public func updateMachines(_ updated: [SettingsMachineRecord]) async {
        guard machines != updated else { return }
        machines = updated
        if state == .chooser { await load(); return }
        guard state != .invalidLink, let environmentID else { return }
        let online = updated.contains { $0.id == environmentID && $0.isOnline }
        if !online {
            updatesTask?.cancel()
            updatesTask = nil
            settingsTask?.cancel()
            settingsTask = nil
            dreamProvidersTask?.cancel()
            dreamProvidersTask = nil
            errorMessage = nil
            state = .offline
            await syncV2()
        } else if state == .offline {
            state = .loading
            await load()
        }
    }

    public func stop() {
        updatesTask?.cancel()
        updatesTask = nil
        settingsTask?.cancel()
        settingsTask = nil
        dreamProvidersTask?.cancel()
        dreamProvidersTask = nil
        leaveUndoScreen?()
        leaveUndoScreen = nil
        unsubscribeOfflineUndo?()
        unsubscribeOfflineUndo = nil
        v2.detachUndoSubscription()
        if state == .connected { state = .loading }
    }
}
