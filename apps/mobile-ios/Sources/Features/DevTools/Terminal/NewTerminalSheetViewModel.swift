import Foundation
import Observation

/// ViewModel for the New Terminal launcher sheet (`NewTerminalSheet.tsx:74-498`).
/// Mirrors RN's machine selection, default execution machine resolution, per-machine folder
/// memory, custom path validation, backing-thread creation, and staged terminal launch handoff.
@Observable
@MainActor
public final class NewTerminalSheetViewModel {
    public enum LoadState: Sendable, Equatable {
        case idle, loading, unattached, loaded, failed(String)
    }

    public struct MachineRowPresentation: Identifiable, Sendable, Equatable {
        public let id: String
        public let label: String
        public let isDirect: Bool
        public let isOnline: Bool
        public let isSelected: Bool
        public let isDisabled: Bool
        public let isDefault: Bool
        public let statusText: String
        public let accessibilityLabel: String

        public init(
            id: String, label: String, isDirect: Bool, isOnline: Bool,
            isSelected: Bool, isDisabled: Bool, isDefault: Bool,
            statusText: String, accessibilityLabel: String
        ) {
            self.id = id
            self.label = label
            self.isDirect = isDirect
            self.isOnline = isOnline
            self.isSelected = isSelected
            self.isDisabled = isDisabled
            self.isDefault = isDefault
            self.statusText = statusText
            self.accessibilityLabel = accessibilityLabel
        }
    }

    public struct NoticeMachineOption: Identifiable, Sendable, Equatable {
        public var id: String { environmentId }
        public let environmentId: String
        public let name: String
        public let available: Bool

        public init(environmentId: String, name: String, available: Bool) {
            self.environmentId = environmentId
            self.name = name
            self.available = available
        }
    }

    private struct FolderChoice: Equatable {
        var machineId: String?
        var picked: String?
        var typed: String
    }

    private struct MachineEntry {
        let id: String
        let nodeId: String
        let label: String
        let transportEnvironmentId: String
        let isDirect: Bool
        let isAwake: Bool
        let canOperateTerminal: Bool
        let needsChat: Bool
        let isOnline: Bool
        let lastUsedAtMs: Int64
    }

    public private(set) var loadState: LoadState = .idle
    public private(set) var snapshot: TerminalLauncherSnapshot?
    public var query: String = ""
    public private(set) var pickedMachine: (id: String, label: String)?
    public private(set) var isCreating: Bool = false
    public private(set) var creationError: String?
    public var isChoosingNoticeMachine: Bool = false
    public private(set) var didRequestClose: Bool = false

    private var folderChoice = FolderChoice(machineId: nil, picked: nil, typed: "")

    @ObservationIgnored private let client: any GoatCoreClientProtocol
    @ObservationIgnored private let folderMemory: TerminalLauncherFolderMemory
    @ObservationIgnored private let lastMachineStore: LastExecutionMachineStore
    @ObservationIgnored private let pendingLaunchStore: PendingTerminalLaunchStore
    @ObservationIgnored private let canOpenNewThreadDraft: Bool
    @ObservationIgnored private let makeUUID: @Sendable () -> String
    @ObservationIgnored private let onClose: @MainActor () -> Void
    @ObservationIgnored private let onOpenTerminal: @MainActor (GoatThreadRef, GoatTerminalTarget) -> Void
    @ObservationIgnored private let onOpenNewThreadDraft: (@MainActor (GoatThreadDraft) -> Void)?
    @ObservationIgnored private var isDismissed: Bool = false
    @ObservationIgnored private var loadGeneration: UInt64 = 0

    public init(
        client: any GoatCoreClientProtocol,
        folderMemory: TerminalLauncherFolderMemory = .shared,
        lastMachineStore: LastExecutionMachineStore = .shared,
        pendingLaunchStore: PendingTerminalLaunchStore = .shared,
        canOpenNewThreadDraft: Bool = false,
        makeUUID: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() },
        onClose: @escaping @MainActor () -> Void = {},
        onOpenTerminal: @escaping @MainActor (GoatThreadRef, GoatTerminalTarget) -> Void = { _, _ in },
        onOpenNewThreadDraft: (@MainActor (GoatThreadDraft) -> Void)? = nil
    ) {
        self.client = client
        self.folderMemory = folderMemory
        self.lastMachineStore = lastMachineStore
        self.pendingLaunchStore = pendingLaunchStore
        self.canOpenNewThreadDraft = canOpenNewThreadDraft
        self.makeUUID = makeUUID
        self.onClose = onClose
        self.onOpenTerminal = onOpenTerminal
        self.onOpenNewThreadDraft = onOpenNewThreadDraft
    }

    // MARK: - Loading

    public func load() async {
        loadGeneration &+= 1
        let generation = loadGeneration
        didRequestClose = false
        if snapshot == nil { loadState = .loading }
        do {
            let loaded = try await client.loadTerminalLauncherSnapshot()
            guard generation == loadGeneration else { return }
            snapshot = loaded
            loadState = .loaded
        } catch is CancellationError {
            if generation == loadGeneration, loadState == .loading { loadState = .idle }
        } catch let error as GoatCoreError {
            guard generation == loadGeneration else { return }
            if case .coreBindingNotAttached = error {
                loadState = .unattached
            } else {
                loadState = .failed(error.localizedDescription)
            }
        } catch {
            guard generation == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func retryExecutionSettings() async { await load() }

    public func applySnapshotForTesting(_ snapshot: TerminalLauncherSnapshot) {
        self.snapshot = snapshot
        self.loadState = .loaded
        self.creationError = nil
        self.didRequestClose = false
    }

    public func markPresented() {
        isDismissed = false
        didRequestClose = false
    }

    public func markDismissed() { isDismissed = true }

    // MARK: - Machine Selection & Resolution

    public func pickMachine(id: String, label: String) {
        pickedMachine = (id: id, label: label)
        creationError = nil
    }

    public func pickMachineFromNotice(id: String) {
        let label = snapshot?.machines.first(where: { $0.id == id })?.label ?? id
        pickedMachine = (id: id, label: label)
        query = ""
        creationError = nil
        isChoosingNoticeMachine = false
    }

    public var executionResolution: TerminalLauncherLogic.ResolvedExecutionMachine {
        guard let config = snapshot?.executionConfig else {
            return TerminalLauncherLogic.resolveDefaultExecutionMachine(
                setting: nil, settingsKnown: false, lastUsedNodeId: nil,
                localNodeId: nil, hubNodeId: nil, fleetKnown: false, machines: []
            )
        }
        let effectiveSettingsKnown = config.settingsKnown && !config.settingsReadFailed
        let lastUsedNodeId = lastMachineStore.lastMachine(primary: config.primaryEnvironmentId)
        return TerminalLauncherLogic.resolveDefaultExecutionMachine(
            setting: effectiveSettingsKnown ? config.defaultExecutionMachineSetting : nil,
            settingsKnown: effectiveSettingsKnown,
            lastUsedNodeId: lastUsedNodeId,
            localNodeId: config.localNodeId,
            hubNodeId: config.hubNodeId,
            fleetKnown: config.fleetKnown,
            machines: executionCandidates
        )
    }

    public var defaultEnvironmentId: String? {
        guard let config = snapshot?.executionConfig else { return nil }
        return TerminalLauncherLogic.resolvedEnvironmentId(
            resolution: executionResolution,
            primaryEnvironmentId: config.primaryEnvironmentId,
            machines: executionCandidates
        )
    }

    public var effectiveMachineId: String? { pickedMachine?.id ?? defaultEnvironmentId }

    public var noticeMessage: String? {
        guard pickedMachine == nil else { return nil }
        return TerminalLauncherLogic.machineBlockMessage(resolution: executionResolution)
    }

    public var showsMachineNotice: Bool { noticeMessage != nil && !machineEntries.isEmpty }
    public var primaryEnvironmentId: String? { snapshot?.executionConfig.primaryEnvironmentId }
    public var canRetryExecutionSettings: Bool { snapshot?.executionConfig.settingsReadFailed == true }

    public var noticeMachineOptions: [NoticeMachineOption] {
        (snapshot?.machines ?? []).map {
            NoticeMachineOption(environmentId: $0.id, name: $0.label, available: $0.isAwake)
        }
    }

    // MARK: - Machine Rows

    public var hasMachines: Bool { !machineEntries.isEmpty }
    public var isSearchVisible: Bool { machineList.searchVisible }
    public var recentMachines: [MachineRowPresentation] { machineList.recent.map(rowPresentation) }
    public var otherMachines: [MachineRowPresentation] { machineList.others.map(rowPresentation) }
    public var othersSectionTitle: String { recentMachines.isEmpty ? TerminalL10n.string(.machine) : TerminalL10n.string(.allMachines) }
    public var selectedMachineLabel: String? { selectedMachine?.label }
    public var isSelectedMachineOnline: Bool { selectedMachine?.isOnline == true }

    public var hasNoSearchMatches: Bool {
        let list = machineList
        return hasMachines && list.recent.isEmpty && list.others.isEmpty
    }

    public var noSearchMatchesMessage: String {
        TerminalL10n.format(.noMachineMatch, query.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    // MARK: - Folder Selection

    public var folderChips: [TerminalLauncherLogic.FolderChip] {
        let usages = selectedMachineChats.compactMap { thread -> TerminalLauncherLogic.FolderUsage? in
            guard let path = folderOf(thread) else { return nil }
            return TerminalLauncherLogic.FolderUsage(path: path, usedAtMs: thread.updatedAtMs)
        }
        return TerminalLauncherLogic.recentFolderChips(usages)
    }

    public var customFolder: String {
        get { folderChoice.machineId == effectiveMachineId ? folderChoice.typed : "" }
        set {
            folderChoice = FolderChoice(
                machineId: effectiveMachineId,
                picked: activePickedFolder,
                typed: newValue
            )
        }
    }

    public func selectFolder(_ path: String) {
        folderChoice = FolderChoice(machineId: effectiveMachineId, picked: path, typed: "")
    }

    public var effectiveFolder: String {
        if let custom = customFolderResult, let path = custom.path { return path }
        if let picked = activePickedFolder { return picked }
        let chips = folderChips
        if let machineId = effectiveMachineId,
           let remembered = folderMemory.lastFolder(for: machineId),
           chips.contains(where: { $0.path == remembered }) {
            return remembered
        }
        return chips.first?.path ?? TerminalLauncherLogic.homeFolder
    }

    public func isFolderChipSelected(_ chip: TerminalLauncherLogic.FolderChip) -> Bool {
        customFolderResult == nil && chip.path == effectiveFolder
    }

    // MARK: - Blocking & Footer State

    public var blockedReason: String? {
        if machineEntries.isEmpty {
            return TerminalL10n.string(.pairMachine)
        }
        if let notice = noticeMessage {
            return notice
        }
        guard let machine = selectedMachine else {
            if let picked = pickedMachine {
                return TerminalL10n.format(.machineRemoved, picked.label)
            }
            return TerminalL10n.string(.noMachineOnline)
        }
        if !machine.isAwake {
            return TerminalL10n.format(.machineOffline, machine.label)
        }
        if !machine.canOperateTerminal {
            return TerminalL10n.string(.noAccess)
        }
        if machine.needsChat {
            return TerminalL10n.format(.noFolders, machine.label)
        }
        if (customFolderResult != nil && customFolderResult?.isOk != true)
            || (isHomeRelative && cdCommand == nil) {
            return TerminalL10n.string(.typeFullPath)
        }
        if resolvedCwd == nil && hostThread != nil {
            return TerminalL10n.string(.chatNoFolder)
        }
        return nil
    }

    public var showsNewThreadAction: Bool {
        selectedMachine?.needsChat == true
            && selectedMachine?.canOperateTerminal == true
            && selectedMachine?.isAwake == true
            && canOpenNewThreadDraft
            && onOpenNewThreadDraft != nil
    }

    public var newThreadActionTitle: String? {
        selectedMachine.map { TerminalL10n.format(.newThreadOn, $0.label) }
    }

    public var footerMessage: String? {
        showsMachineNotice ? nil : (blockedReason ?? creationError)
    }

    public var footerSummary: String? {
        footerMessage == nil ? selectedMachine.map { "\($0.label) · \(effectiveFolder)" } : nil
    }

    public var isOpenButtonDisabled: Bool {
        loadState != .loaded || blockedReason != nil || isCreating
    }

    public var openButtonTitle: String {
        isCreating ? TerminalL10n.string(.opening) : TerminalL10n.string(.open)
    }

    // MARK: - Launch Actions

    public func openNewThreadOnSelectedMachine() {
        guard !didRequestClose,
              !isDismissed,
              let machine = selectedMachine,
              showsNewThreadAction,
              let openDraft = onOpenNewThreadDraft else { return }
        didRequestClose = true
        onClose()
        openDraft(
            GoatThreadDraft(
                requestId: makeUUID(),
                environmentId: machine.id,
                projectId: TerminalLauncherLogic.noProjectStartLocationID,
                defaultMachine: false
            )
        )
    }

    public func openTerminal() async {
        guard loadState == .loaded,
              !didRequestClose,
              !isDismissed,
              blockedReason == nil,
              !isCreating,
              let snapshot,
              let machine = selectedMachine,
              let machineId = effectiveMachineId else { return }

        let folder = effectiveFolder
        let initialInput = cdCommand
        let targetCwd = resolvedCwd ?? (isHomeRelative ? "/" : folder)

        let targetThreadId: String
        if let existingThread = hostThread {
            targetThreadId = existingThread.threadId
        } else {
            guard let createdId = await createBackingThread(
                snapshot: snapshot,
                transportEnvironmentId: machine.transportEnvironmentId,
                targetCwd: targetCwd
            ) else { return }
            targetThreadId = createdId
        }

        let threadKey = TerminalLauncherSnapshot.threadKey(
            environmentId: machine.transportEnvironmentId,
            threadId: targetThreadId
        )
        let listedIds = snapshot.listedTerminalIdsByThreadKey[threadKey] ?? []
        let terminalId = TerminalLauncherLogic.nextOpenTerminalId(
            listedTerminalIds: listedIds,
            uniqueSuffix: makeUUID()
        )
        let primaryEnvironmentId = snapshot.executionConfig.primaryEnvironmentId
        let memory = folderMemory
        let machineStore = lastMachineStore
        pendingLaunchStore.stage(
            environmentId: machine.transportEnvironmentId,
            threadId: targetThreadId,
            terminalId: terminalId,
            launch: PendingTerminalLaunch(
                cwd: targetCwd,
                worktreePath: nil,
                initialInput: initialInput,
                onOpened: { @MainActor in
                    memory.remember(machineId: machineId, folder: folder)
                    machineStore.remember(primary: primaryEnvironmentId, environmentId: machineId)
                }
            )
        )
        didRequestClose = true
        onClose()
        onOpenTerminal(
            GoatThreadRef(environmentId: machine.transportEnvironmentId, threadId: targetThreadId),
            .existing(terminalId: terminalId)
        )
    }

    // MARK: - Private Computations

    private func createBackingThread(
        snapshot: TerminalLauncherSnapshot,
        transportEnvironmentId: String,
        targetCwd: String
    ) async -> String? {
        isCreating = true
        creationError = nil
        let modelOptions = snapshot.modelOptionsByEnvironmentId[transportEnvironmentId] ?? []
        guard let modelSelection = TerminalLauncherLogic.resolveNewTaskModelSelection(modelOptions: modelOptions) else {
            isCreating = false
            creationError = TerminalL10n.string(.noModels)
            return nil
        }
        let request = CreateTerminalBackingThreadRequest(
            environmentId: transportEnvironmentId,
            threadId: makeUUID(),
            projectId: "goat2-folder:\(targetCwd)",
            title: "New chat",
            modelSelection: modelSelection,
            runtimeMode: "full-access",
            interactionMode: "default",
            branch: nil,
            worktreePath: nil,
            creationSource: "mobile"
        )
        let createdId: String
        do {
            createdId = try await client.createTerminalBackingThread(request)
        } catch {
            isCreating = false
            guard !isDismissed else { return nil }
            let message = error.localizedDescription
            creationError = message.isEmpty ? TerminalL10n.string(.error) : message
            return nil
        }
        isCreating = false
        guard !isDismissed else { return nil }
        guard !createdId.isEmpty else {
            creationError = TerminalL10n.string(.error)
            return nil
        }
        return createdId
    }

    private var executionCandidates: [TerminalLauncherLogic.ExecutionMachineCandidate] {
        (snapshot?.machines ?? []).map {
            TerminalLauncherLogic.ExecutionMachineCandidate(
                environmentId: $0.id, nodeId: $0.nodeId, name: $0.label, available: $0.isAwake
            )
        }
    }

    private func folderOf(_ thread: TerminalLauncherThreadInfo) -> String? {
        let path = thread.worktreePath ?? thread.projectWorkspaceRoot
        guard let path, TerminalLauncherLogic.isAbsoluteFolder(path) else { return nil }
        return path
    }

    private func chatsOn(_ machineId: String) -> [TerminalLauncherThreadInfo] {
        guard let snapshot else { return [] }
        return snapshot.threads
            .filter { thread in
                !thread.isSideChat
                    && TerminalLauncherLogic.threadMachineKey(
                        environmentId: thread.environmentId,
                        threadId: thread.threadId,
                        remoteMachineNodeId: thread.remoteMachineNodeId
                    ) == machineId
                    && folderOf(thread) != nil
            }
            .sorted { $0.updatedAtMs > $1.updatedAtMs }
    }

    private var machineEntries: [MachineEntry] {
        (snapshot?.machines ?? []).map { machine in
            let chats = chatsOn(machine.id)
            let reachable = machine.isAwake && machine.canOperateTerminal
            let needsChat = !machine.isDirect && chats.isEmpty
            return MachineEntry(
                id: machine.id,
                nodeId: machine.nodeId,
                label: machine.label,
                transportEnvironmentId: machine.transportEnvironmentId,
                isDirect: machine.isDirect,
                isAwake: machine.isAwake,
                canOperateTerminal: machine.canOperateTerminal,
                needsChat: needsChat,
                isOnline: reachable && (machine.isDirect || !chats.isEmpty),
                lastUsedAtMs: chats.first?.updatedAtMs ?? 0
            )
        }
    }

    private var machineList: TerminalLauncherLogic.LauncherMachineList {
        let inputs = machineEntries.map {
            TerminalLauncherLogic.LauncherMachineInput(
                id: $0.id, label: $0.label, online: $0.isOnline, lastUsedAtMs: $0.lastUsedAtMs
            )
        }
        return TerminalLauncherLogic.terminalLauncherMachines(
            machines: inputs, lastPickedId: pickedMachine?.id, query: query
        )
    }

    private var selectedMachine: MachineEntry? {
        effectiveMachineId.flatMap { id in machineEntries.first { $0.id == id } }
    }

    private var selectedMachineChats: [TerminalLauncherThreadInfo] {
        effectiveMachineId.map(chatsOn) ?? []
    }

    private var activePickedFolder: String? {
        folderChoice.machineId == effectiveMachineId ? folderChoice.picked : nil
    }

    private var customFolderResult: TerminalLauncherLogic.SheetFolderResult? {
        let trimmed = customFolder.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        return TerminalLauncherLogic.resolveTerminalSheetFolder(customFolder)
    }

    private var hostThread: TerminalLauncherThreadInfo? {
        let folder = effectiveFolder
        let chats = selectedMachineChats
        return chats.first { thread in
            guard let path = folderOf(thread) else { return false }
            return path == folder || TerminalLauncherLogic.trimTrailingSlash(path) == folder
        } ?? chats.first
    }

    private var isHomeRelative: Bool { TerminalLauncherLogic.isHomeRelative(effectiveFolder) }
    private var cdCommand: String? { isHomeRelative ? TerminalLauncherLogic.homeRelativeCd(effectiveFolder) : nil }
    private var resolvedCwd: String? { isHomeRelative ? hostThread.flatMap(folderOf) : effectiveFolder }

    private func rowPresentation(_ row: TerminalLauncherLogic.LauncherMachineRow) -> MachineRowPresentation {
        let entry = machineEntries.first { $0.id == row.id }
        let statusText: String
        if let entry {
            if !entry.isAwake {
                statusText = TerminalL10n.string(.offline)
            } else if !entry.canOperateTerminal {
                statusText = TerminalL10n.string(.noAccess)
            } else if entry.needsChat {
                statusText = TerminalL10n.string(.startChatFirst)
            } else {
                statusText = TerminalL10n.string(.online)
            }
        } else {
            statusText = TerminalL10n.string(.offline)
        }
        return MachineRowPresentation(
            id: row.id,
            label: row.label,
            isDirect: entry?.isDirect ?? true,
            isOnline: row.online,
            isSelected: row.id == effectiveMachineId,
            isDisabled: row.disabled,
            isDefault: row.id == defaultEnvironmentId,
            statusText: statusText,
            accessibilityLabel: "\(row.label), \(statusText)"
        )
    }
}
