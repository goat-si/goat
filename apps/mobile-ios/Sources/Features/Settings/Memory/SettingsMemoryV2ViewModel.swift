import Foundation
import Observation

/// Interactive state and Overview actions for MemoryV2Screen (apps/mobile/src/features/settings/MemoryV2Screen.tsx:524-960).
@Observable @MainActor
public final class SettingsMemoryV2ViewModel {
    public struct UndoState: Equatable, Sendable {
        public let path: String
        public let content: String
        public var failed: Bool
        public var queued: Bool
    }

    public private(set) var snapshot: SettingsMemoryV2Snapshot?
    public private(set) var online: Bool
    public private(set) var deviceLabel: String
    public private(set) var settingsAccess: SettingsMemoryV2SettingsAccess
    public private(set) var dreamConsent: SettingsMemoryV2DreamConsent?
    public var actions: SettingsMemoryV2Actions
    public let environmentID: String

    // Overview state
    public var scope: SettingsMemoryV2Scope = .all
    public var searchDraft: String = ""
    public private(set) var submittedQuery: String = ""
    public private(set) var searchLoading: Bool = false
    public private(set) var searchError: Bool = false
    public private(set) var searchIncomplete: Bool = false
    private var serverSearchHits: [SettingsMemoryV2SearchHit] = []
    private var searchGeneration: Int = 0

    public private(set) var selectedPath: String?
    public private(set) var historyFile: SettingsMemoryV2FileItem?
    public private(set) var historyError: String?
    private var loadedHistoryKey: String?
    private var historyGeneration: Int = 0
    public var entityFilter: String = "all"

    public private(set) var removedPaths: [String] = []
    public private(set) var confirmRemovePath: String?
    public private(set) var removing: Bool = false
    public private(set) var undo: UndoState?
    public private(set) var undoBusy: Bool = false
    public var forgetTarget: SettingsMemoryV2FileItem?
    public var resetBotTarget: String?
    public var fileEditor: SettingsMemoryFileEditorModel?

    public func canEdit(_ file: SettingsMemoryV2FileItem) -> Bool {
        online && actions.onReadFileText != nil && actions.onSaveFileText != nil && SettingsMemoryFileLimits.isEditable(file)
    }

    public func beginEditing(_ file: SettingsMemoryV2FileItem) {
        guard canEdit(file), let load = actions.onReadFileText, let save = actions.onSaveFileText else { return }
        fileEditor = SettingsMemoryFileEditorModel(path: file.path, load: load, save: save)
    }
    public var notice: String?

    // History state
    public var historyFilter: SettingsMemoryV2HistoryFilter = .all
    public internal(set) var expandedRunIDs: Set<String> = []
    public var showDiffMeta: Bool = false
    public var confirmRevertRunID: String?
    public internal(set) var revertedRunIDs: Set<String> = []

    // Configure optimistic overrides (MemoryV2Screen.tsx:224-236, 620-626)
    var overrideMemoryEnabled: Bool?
    var overrideRetention: String?
    var overrideRequireL1Approval: Bool?
    var overrideDreamEnabled: Bool?
    var overrideDreamStage: SettingsMemoryV2DreamStage??
    var overrideSemanticEnabled: Bool?
    var overrideSyncEnabled: Bool?
    var overrideBotIsolation: [String: Bool] = [:]
    private var seenHostConfig: String?

    let undoQueue: SettingsMemoryUndoQueue
    let onSelectTab: (@MainActor (SettingsMemoryRouteViewModel.Tab) -> Void)?
    @ObservationIgnored private var unsubscribeUndoQueue: (@MainActor () -> Void)?

    public init(
        environmentID: String,
        deviceLabel: String = "",
        snapshot: SettingsMemoryV2Snapshot? = nil,
        actions: SettingsMemoryV2Actions = .init(),
        online: Bool = true,
        dreamConsent: SettingsMemoryV2DreamConsent? = nil,
        settingsAccess: SettingsMemoryV2SettingsAccess = .init(),
        undoQueue: SettingsMemoryUndoQueue = .shared,
        onSelectTab: (@MainActor (SettingsMemoryRouteViewModel.Tab) -> Void)? = nil
    ) {
        self.environmentID = environmentID
        self.deviceLabel = deviceLabel
        self.snapshot = snapshot
        self.actions = actions
        self.online = online
        self.dreamConsent = dreamConsent
        self.settingsAccess = settingsAccess
        self.undoQueue = undoQueue
        self.onSelectTab = onSelectTab
        self.selectedPath = snapshot?.files.first?.path
        self.seenHostConfig = snapshot.map(Self.hostConfigKey)
        if let queued = undoQueue.read(), queued.environmentID == environmentID, queued.deviceID == snapshot?.deviceID {
            self.undo = UndoState(path: queued.path, content: queued.content, failed: queued.failed, queued: true)
        }
        // MemoryV2Screen.tsx:585-589: reflect background completion/failure if screen reopens during a write.
        self.unsubscribeUndoQueue = undoQueue.subscribe { [weak self] in
            guard let self, let current = self.undo, current.queued else { return }
            guard let queued = self.undoQueue.read() else {
                self.undo = nil
                return
            }
            if queued.failed {
                self.undo = UndoState(path: current.path, content: current.content, failed: true, queued: true)
            }
        }
    }

    public func detachUndoSubscription() {
        unsubscribeUndoQueue?()
        unsubscribeUndoQueue = nil
    }

    private static func hostConfigKey(_ s: SettingsMemoryV2Snapshot) -> String {
        "\(s.memoryEnabled)|\(s.episodicRetention)|\(s.dreamRequireL1Approval)|\(s.dreamEnabled)"
    }

    public func applyUpdate(
        snapshot: SettingsMemoryV2Snapshot?,
        deviceLabel: String,
        online: Bool,
        actions: SettingsMemoryV2Actions,
        dreamConsent: SettingsMemoryV2DreamConsent?,
        settingsAccess: SettingsMemoryV2SettingsAccess
    ) async {
        let previousFileKey = selectedFileKey
        self.deviceLabel = deviceLabel
        self.online = online
        self.actions = actions
        self.dreamConsent = dreamConsent
        self.settingsAccess = settingsAccess
        if let snapshot {
            let configKey = Self.hostConfigKey(snapshot)
            if seenHostConfig != configKey {
                seenHostConfig = configKey
                overrideMemoryEnabled = nil
                overrideRetention = nil
                overrideRequireL1Approval = nil
                overrideDreamEnabled = nil
            }
            self.snapshot = snapshot
            if selectedPath == nil || !snapshot.files.contains(where: { $0.path == selectedPath }) {
                selectedPath = snapshot.files.first?.path
            }
            // MemoryV2Screen.tsx:579-582: adopt any queued restore once the matching snapshot deviceID arrives.
            if let queued = undoQueue.read(),
               queued.environmentID == environmentID,
               let deviceID = snapshot.deviceID,
               queued.deviceID == deviceID {
                if undo == nil || undo?.queued == true {
                    undo = UndoState(path: queued.path, content: queued.content, failed: queued.failed, queued: true)
                }
            }
        }
        let nextFileKey = selectedFileKey
        if nextFileKey != previousFileKey || (loadedHistoryKey != nil && loadedHistoryKey != nextFileKey) {
            // MemoryV2Screen.tsx:717-740: clear stale history whenever path or timestamp changes.
            historyGeneration += 1
            historyFile = nil
            loadedHistoryKey = nil
            historyError = nil
            if nextFileKey != nil && actions.onLoadFileHistory != nil {
                await loadSelectedFileHistory()
            }
        }
        await reconcileQueuedUndoIfNeeded()
    }

    // MARK: - Derived state

    public var memoryEnabled: Bool { overrideMemoryEnabled ?? snapshot?.memoryEnabled ?? false }
    public var retention: String { overrideRetention ?? snapshot?.episodicRetention ?? "90d" }
    public var requireL1Approval: Bool { overrideRequireL1Approval ?? snapshot?.dreamRequireL1Approval ?? false }
    public var dreamEnabled: Bool { overrideDreamEnabled ?? snapshot?.dreamEnabled ?? false }
    public var dreamStage: SettingsMemoryV2DreamStage? {
        if let override = overrideDreamStage { return override }
        return snapshot?.dreamStage
    }
    public var semanticEnabled: Bool { overrideSemanticEnabled ?? snapshot?.semantic.enabled ?? false }
    public var syncEnabled: Bool { overrideSyncEnabled ?? snapshot?.sync.enabled ?? false }
    public var canEditSettings: Bool { settingsAccess.unavailableReason == nil && actions.onToggleMemory != nil }
    public var settingsBusy: Bool { settingsAccess.busy }

    public var visibleFiles: [SettingsMemoryV2FileItem] {
        (snapshot?.files ?? []).filter { !removedPaths.contains($0.path) }
    }

    /// Without "all", which is the filter for every kind.
    public var entityKinds: [String] {
        let kinds = visibleFiles.compactMap { file -> String? in
            guard SettingsMemoryV2Helpers.fileMatchesScope(file, scope: scope),
                  file.group == .people, let kind = file.entityKind, kind != "all" else { return nil }
            return kind
        }
        return Array(Set(kinds)).sorted()
    }

    public var activeEntityFilter: String {
        entityKinds.contains(entityFilter) ? entityFilter : "all"
    }

    public var fileSections: [SettingsMemoryV2FileSection] {
        let filtered = visibleFiles.filter { file in
            file.group != .external && (file.group != .people || activeEntityFilter == "all" || file.entityKind == activeEntityFilter)
        }
        return SettingsMemoryV2Helpers.groupFiles(filtered, scope: scope)
    }

    public var groupedSections: [SettingsMemoryV2FileSection] {
        var sections = fileSections
        let externalOrder = SettingsMemoryV2Helpers.fileGroupOrder.firstIndex(of: .external) ?? sections.count
        let insertAt = sections.firstIndex { section in
            (SettingsMemoryV2Helpers.fileGroupOrder.firstIndex(of: section.group) ?? 0) > externalOrder
        } ?? sections.count
        sections.insert(SettingsMemoryV2FileSection(group: .external, label: GoatL10n.sourceText("External Sources"), files: []), at: insertAt)
        return sections
    }

    public var searchHits: [SettingsMemoryV2SearchHit] {
        var hits = serverSearchHits.filter { hit in
            if removedPaths.contains(hit.path) { return false }
            if scope == .all { return true }
            guard let file = visibleFiles.first(where: { $0.path == hit.path }) else { return false }
            return SettingsMemoryV2Helpers.fileMatchesScope(file, scope: scope)
        }
        let query = submittedQuery.lowercased()
        if !query.isEmpty {
            for file in visibleFiles {
                if SettingsMemoryV2Helpers.fileMatchesScope(file, scope: scope),
                   (file.path.lowercased().contains(query) || file.title.lowercased().contains(query)),
                   !serverSearchHits.contains(where: { $0.path == file.path }) {
                    hits.append(SettingsMemoryV2SearchHit(path: file.path, excerpt: ""))
                }
            }
        }
        return hits
    }

    public var selectedFileBase: SettingsMemoryV2FileItem? {
        visibleFiles.first(where: { $0.path == selectedPath }) ?? visibleFiles.first
    }

    public var selectedFileKey: String? {
        selectedFileBase.map { "\($0.path):\($0.updatedAt)" }
    }

    public var selectedFile: SettingsMemoryV2FileItem? {
        if let historyFile, let base = selectedFileBase,
           historyFile.path == base.path,
           loadedHistoryKey == selectedFileKey {
            return historyFile
        }
        return selectedFileBase
    }

    public var effectiveBots: [SettingsMemoryV2BotConfig] {
        (snapshot?.bots ?? []).map { bot in
            SettingsMemoryV2BotConfig(
                botID: bot.botID, name: bot.name,
                excludeSharedMemory: overrideBotIsolation[bot.botID] ?? bot.excludeSharedMemory,
                botMemoryCharsUsed: bot.botMemoryCharsUsed, botMemoryCharsBudget: bot.botMemoryCharsBudget
            )
        }
    }

    public var effectiveSlots: [SettingsMemoryV2PromptSlot] {
        guard let snapshot else { return [] }
        let updated = SettingsMemoryV2Snapshot(
            deviceID: snapshot.deviceID, deviceLabel: snapshot.deviceLabel, memoryEnabled: snapshot.memoryEnabled,
            hasGitDir: snapshot.hasGitDir, syncedDeviceCount: snapshot.syncedDeviceCount, totalDeviceCount: snapshot.totalDeviceCount,
            episodicRetention: snapshot.episodicRetention, dreamEnabled: snapshot.dreamEnabled,
            dreamRequireL1Approval: snapshot.dreamRequireL1Approval, dreamLeaderDevice: snapshot.dreamLeaderDevice,
            isDreamLeader: snapshot.isDreamLeader, dreamLastRunAt: snapshot.dreamLastRunAt,
            dreamPendingSessions: snapshot.dreamPendingSessions, dreamStage: snapshot.dreamStage,
            semantic: snapshot.semantic, sync: snapshot.sync, storage: snapshot.storage,
            externalSources: snapshot.externalSources, files: snapshot.files, historyRuns: snapshot.historyRuns,
            bots: effectiveBots, botConfigurationAvailable: snapshot.botConfigurationAvailable,
            effectivePromptSlots: snapshot.effectivePromptSlots
        )
        return SettingsMemoryV2Helpers.resolveEffectivePromptSlots(updated, scope: scope)
    }

    public var historyDayGroups: [SettingsMemoryHistoryDayGroup] {
        SettingsMemoryV2Helpers.groupHistoryRunsByDay(snapshot?.historyRuns ?? [], filter: historyFilter)
    }

    public var authorizedProviders: Set<String> {
        guard let list = dreamConsent?.authorized else { return [] }
        return Set(consentRows.map(\.instanceID).filter { SettingsMemoryDreamConsentRules.isAllowed(list, provider: $0) })
    }

    public var consentRows: [SettingsMemoryV2DreamProviderItem] {
        guard let dreamConsent else { return [] }
        let providers = dreamConsent.providers ?? []
        let named = SettingsMemoryDreamConsentRules.namedProviders(dreamConsent.authorized)
        let known = providers.filter { $0.canAuthorize || named.contains($0.instanceID) }
        let orphaned = named
            .filter { id in !providers.contains(where: { $0.instanceID == id }) }
            .map { SettingsMemoryV2DreamProviderItem(instanceID: $0, name: $0, canAuthorize: false) }
        return known + orphaned
    }

    // MARK: - Overview Actions

    public func selectFile(path: String) async {
        selectedPath = path
        confirmRemovePath = nil
        await loadSelectedFileHistory()
    }

    public func syncSelectedFileHistory() async {
        guard let currentKey = selectedFileKey else {
            historyGeneration += 1
            historyFile = nil
            loadedHistoryKey = nil
            historyError = nil
            return
        }
        if loadedHistoryKey == currentKey, historyFile != nil { return }
        await loadSelectedFileHistory()
    }

    public func loadSelectedFileHistory() async {
        historyGeneration += 1
        let gen = historyGeneration
        let requestedKey = selectedFileKey
        historyFile = nil
        loadedHistoryKey = nil
        historyError = nil
        guard let base = selectedFileBase, let requestedKey, let loader = actions.onLoadFileHistory else { return }
        do {
            let loaded = try await loader(base.path)
            guard gen == historyGeneration, selectedFileKey == requestedKey else { return }
            historyFile = loaded
            loadedHistoryKey = requestedKey
            historyError = nil
        } catch {
            guard gen == historyGeneration else { return }
            let msg = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            historyError = msg.isEmpty ? GoatL10n.sourceText("The host could not complete this request.") : msg
        }
    }

    public func submitSearch() async {
        let trimmed = searchDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        submittedQuery = trimmed
        searchGeneration += 1
        let gen = searchGeneration
        guard !trimmed.isEmpty else {
            searchLoading = false; searchError = false; searchIncomplete = false; serverSearchHits = []
            return
        }
        searchLoading = true; searchError = false; searchIncomplete = false; serverSearchHits = []
        guard let onSearch = actions.onSearch else { searchLoading = false; searchError = true; return }
        do {
            let response = try await onSearch(trimmed)
            guard gen == searchGeneration else { return }
            searchLoading = false; searchError = false
            searchIncomplete = response.incomplete
            serverSearchHits = response.hits
        } catch {
            guard gen == searchGeneration else { return }
            searchLoading = false; searchError = true; searchIncomplete = false; serverSearchHits = []
        }
    }

    public func clearSearch() {
        searchDraft = ""; submittedQuery = ""; searchGeneration += 1
        searchLoading = false; searchError = false; searchIncomplete = false; serverSearchHits = []
    }

    /// Shows a page that was just saved, also when an earlier removal still hides its path.
    func showSavedFile(path: String) {
        removedPaths.removeAll { $0 == path }
        confirmRemovePath = nil
        selectedPath = path
    }

    public func requestRemove(path: String) { confirmRemovePath = path }
    public func cancelRemove() { confirmRemovePath = nil }

    public func confirmRemove(path: String) async {
        guard online, undo?.queued != true, let onRemove = actions.onRemoveFile, actions.onUndoRemove != nil,
              !removing, !undoBusy else { return }
        removing = true; notice = nil
        defer { removing = false }
        do {
            let content = try await onRemove(path)
            if !removedPaths.contains(path) { removedPaths.append(path) }
            confirmRemovePath = nil
            undo = UndoState(path: path, content: content, failed: false, queued: false)
        } catch {
            notice = GoatL10n.sourceText("Could not remove this file. Please try again.")
        }
    }

    public func performUndo() async {
        guard let currentUndo = undo, !undoBusy, !removing else { return }
        if !online {
            guard let deviceID = snapshot?.deviceID, !deviceID.isEmpty else {
                notice = GoatL10n.sourceText("Could not queue the restore without a device ID.")
                return
            }
            undoBusy = true
            defer { undoBusy = false }
            do {
                try undoQueue.queue(SettingsMemoryQueuedUndo(
                    environmentID: environmentID, path: currentUndo.path,
                    content: currentUndo.content, deviceID: deviceID, machine: deviceLabel
                ))
                undo = UndoState(path: currentUndo.path, content: currentUndo.content, failed: false, queued: true)
            } catch {
                undo = UndoState(path: currentUndo.path, content: currentUndo.content, failed: true, queued: currentUndo.queued)
                notice = GoatL10n.sourceText("Could not queue the restore. Please try again.")
            }
            return
        }
        guard let onUndo = actions.onUndoRemove else { return }
        if currentUndo.queued && !undoQueue.claim() { return }
        undoBusy = true
        defer { undoBusy = false; if currentUndo.queued { undoQueue.release() } }
        let undoName = SettingsMemoryV2Helpers.fileDisplayName(for: currentUndo.path)
        do {
            let result = try await onUndo(currentUndo.path, currentUndo.content)
            if currentUndo.queued {
                do { try undoQueue.clear() } catch {
                    undoQueue.forget(); undo = nil
                    notice = GoatL10n.sourceText("The restore finished, but its saved notice could not be cleared. Restarting GOAT may show an outdated notice.")
                    return
                }
            }
            removedPaths.removeAll { $0 == currentUndo.path }
            notice = result == .conflict
                ? GoatL10n.sourceText("A file with that name exists again; nothing was overwritten.")
                : GoatL10n.sourceText("Restored \(undoName)")
            undo = nil
        } catch {
            if currentUndo.queued { undoQueue.fail() }
            undo = UndoState(path: currentUndo.path, content: currentUndo.content, failed: true, queued: currentUndo.queued)
        }
    }

    public func cancelQueuedUndo() {
        guard undoQueue.claim() else { return }
        undoBusy = true
        defer { undoBusy = false; undoQueue.release() }
        do { try undoQueue.clear(); undo = nil } catch { notice = GoatL10n.sourceText("Could not cancel the restore. Please try again.") }
    }

    public func reconcileQueuedUndoIfNeeded() async {
        if let queued = undoQueue.read(), queued.environmentID == environmentID,
           let deviceID = snapshot?.deviceID, queued.deviceID != deviceID {
            if undoQueue.claim() {
                defer { undoQueue.release() }
                do { try undoQueue.clear() } catch { notice = GoatL10n.sourceText("Could not cancel the restore. Please try again.") }
            }
            if undo?.queued == true { undo = nil }
            return
        }
        if online, let currentUndo = undo, currentUndo.queued, !currentUndo.failed, actions.onUndoRemove != nil, !undoBusy {
            await performUndo()
        }
    }

    public func confirmPermanentForget() async {
        guard let target = forgetTarget else { return }
        guard let handler = actions.onPermanentForgetFile else {
            notice = GoatL10n.sourceText("This action is not available for this connection.")
            return
        }
        await runAction({ try await handler(target.path) }) {
            if !self.removedPaths.contains(target.path) { self.removedPaths.append(target.path) }
            self.forgetTarget = nil
            self.notice = GoatL10n.sourceText("Permanently forgot \(target.path).")
        }
    }

    /// Takes the bot the alert named: the alert clears `resetBotTarget` before its button's task runs.
    public func confirmResetBotMemory(_ botID: String) async {
        resetBotTarget = nil
        guard let handler = actions.onResetBotMemory else {
            notice = GoatL10n.sourceText("This action is not available for this connection.")
            return
        }
        await runAction({ try await handler(botID) }) {}
    }

    func runAction(_ handler: (@MainActor () async throws -> Void)?, onSuccess: @MainActor () -> Void) async {
        guard let handler else { notice = GoatL10n.sourceText("This action is not available for this connection."); return }
        do { try await handler(); onSuccess() } catch {
            let msg = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            notice = msg.isEmpty ? GoatL10n.sourceText("The host could not complete this request.") : msg
        }
    }

    func runSettingsAction(_ handler: @MainActor () async throws -> Void, onSuccess: @MainActor () -> Void) async {
        notice = nil
        do { try await handler(); onSuccess() } catch {
            let msg = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            notice = msg.isEmpty ? GoatL10n.sourceText("The host could not complete this request.") : msg
        }
    }
}
