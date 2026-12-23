import Foundation
import Observation

/// Alert surfaced by `NewTaskDraftViewModel` (RN `Dialog.alert` in `NewTaskDraftScreen.tsx`).
public struct NewTaskDraftAlert: Identifiable, Sendable, Equatable {
    public let id = UUID()
    public var title: String
    public var message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.title == rhs.title && lhs.message == rhs.message
    }
}

/// Upload lifecycle of a draft attachment on a fleet machine (RN `ComposerAttachmentUploadState`).
public enum NewTaskAttachmentUploadState: Sendable, Equatable, Hashable {
    case idle
    case uploading(progress: Double)
    case uploaded(NewTaskUploadedAttachment)
    case failed(String)
}

/// A draft attachment paired with its current upload state.
public struct NewTaskDraftAttachment: Identifiable, Sendable, Equatable, Hashable {
    public let item: ComposerAttachmentItem
    public let uploadState: NewTaskAttachmentUploadState

    public var id: String { item.id }

    public init(item: ComposerAttachmentItem, uploadState: NewTaskAttachmentUploadState) {
        self.item = item
        self.uploadState = uploadState
    }
}

/// RN `describeUnavailableModelSelection` (`apps/mobile/src/lib/modelOptions.ts:195-212`).
public enum NewTaskUnavailableModelReason: Sendable, Equatable {
    case disabledForProject
    case antigravityUnavailable

    public var alertTitle: String {
        switch self {
        case .disabledForProject:
            return "Model turned off for this project"
        case .antigravityUnavailable:
            return "Antigravity model unavailable"
        }
    }

    public var alertMessage: String {
        switch self {
        case .disabledForProject:
            return "Turn it back on from web or desktop, or choose another model."
        case .antigravityUnavailable:
            return "Set up Antigravity on web or desktop, or choose another model."
        }
    }
}

/// Thread-safe holder so `NewTaskDraftViewModel.deinit` can cancel active upload tasks under Swift 6.
final class DraftUploadTaskBag: @unchecked Sendable {
    private let lock = NSLock()
    private var tasks: [String: Task<Void, Never>] = [:]

    func set(_ task: Task<Void, Never>, for id: String) {
        let old = lock.withLock { () -> Task<Void, Never>? in
            let previous = tasks[id]
            tasks[id] = task
            return previous
        }
        old?.cancel()
    }

    func remove(for id: String) {
        let old = lock.withLock { tasks.removeValue(forKey: id) }
        old?.cancel()
    }

    func cancelAll() {
        let all = lock.withLock { () -> [Task<Void, Never>] in
            let values = Array(tasks.values)
            tasks.removeAll()
            return values
        }
        for task in all { task.cancel() }
    }
}

struct FleetCreationMetadata: Sendable, Equatable {
    let threadId: String
    let commandId: String
    let messageId: String
    let createdAt: Date
}

/// Native SwiftUI port of RN's New thread draft state and send controller (`NewTaskDraftScreen.tsx` + PR #6520).
@MainActor
@Observable
public final class NewTaskDraftViewModel {
    /// RN `PROVIDER_SEND_TURN_MAX_ATTACHMENTS` (`packages/contracts/src/chatAttachment.ts:14`).
    public static let defaultMaxAttachments = 100
    /// Posted whenever a draft view model's submitting or fleet attachment upload failure state changes.
    public static let liveStateDidChangeNotification = Notification.Name("si.goat.native.newTaskDraftLiveStateDidChange")

    public let draftId: String
    public let flow: NewTaskFlowStore
    @ObservationIgnored let onOpenThread: @MainActor (GoatThreadRef) -> Void
    @ObservationIgnored let makeID: @Sendable () -> String
    @ObservationIgnored let now: @Sendable () -> Date

    /// True when opened from Add project with `cloning == "1"`, before the project appears in the snapshot.
    public var isCloningHandoff: Bool
    /// Live dictation/recording lock (RN `voiceInput.blocksSubmission`).
    public var isVoiceRecording = false
    /// Optional explicit override when a host reports a project-disabled or Antigravity-unavailable model.
    public var unavailableModelOverride: NewTaskUnavailableModelReason?

    public internal(set) var isSubmitting = false {
        didSet {
            if isSubmitting != oldValue {
                Self.postLiveStateDidChange(draftId: draftId)
            }
        }
    }
    public var alert: NewTaskDraftAlert?
    public internal(set) var attachmentUploadStates: [String: NewTaskAttachmentUploadState] = [:] {
        didSet {
            if Self.failedUploadSignature(attachmentUploadStates) != Self.failedUploadSignature(oldValue) {
                Self.postLiveStateDidChange(draftId: draftId)
            }
        }
    }

    private static func failedUploadSignature(_ states: [String: NewTaskAttachmentUploadState]) -> [String: String] {
        var failed: [String: String] = [:]
        for (id, state) in states {
            if case .failed(let message) = state { failed[id] = message }
        }
        return failed
    }

    private static func postLiveStateDidChange(draftId: String) {
        NotificationCenter.default.post(
            name: liveStateDidChangeNotification,
            object: nil,
            userInfo: ["draftId": draftId]
        )
    }

    var storeRevision = 0
    @ObservationIgnored let uploadTaskBag = DraftUploadTaskBag()
    @ObservationIgnored var uploadGenerations: [String: Int] = [:]
    @ObservationIgnored var activeUploadTransportID: String?
    @ObservationIgnored var fleetCreationMetadata: FleetCreationMetadata?
    @ObservationIgnored private nonisolated(unsafe) var storeObserver: (any NSObjectProtocol)?

    public init(
        draftId: String,
        flow: NewTaskFlowStore,
        onOpenThread: @escaping @MainActor (GoatThreadRef) -> Void,
        isCloningHandoff: Bool = false,
        makeID: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() },
        now: @escaping @Sendable () -> Date = Date.init
    ) {
        self.draftId = draftId
        self.flow = flow
        self.onOpenThread = onOpenThread
        self.isCloningHandoff = isCloningHandoff
        self.makeID = makeID
        self.now = now
        self.storeObserver = NotificationCenter.default.addObserver(
            forName: NewTaskDraftStore.errorDidChangeNotification,
            object: flow.store,
            queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.syncFromStore()
            }
        }
        syncFleetUploads()
    }

    deinit {
        if let observer = storeObserver {
            NotificationCenter.default.removeObserver(observer)
        }
        uploadTaskBag.cancelAll()
    }

    // MARK: - Store-backed draft properties

    public var record: NewTaskDraftRecord? {
        _ = storeRevision
        return flow.store.record(draftId)
    }

    @ObservationIgnored var composerMentions = ComposerMentionText()

    /// The stored draft. The editor shows `composerText`, where a picked reference reads as a mention.
    public var text: String {
        get { record?.text ?? "" }
        set {
            guard newValue != record?.text else { return }
            flow.store.update(draftId) { $0.text = newValue }
            storeRevision &+= 1
        }
    }

    public var attachments: [ComposerAttachmentItem] {
        get { record?.attachmentItems ?? [] }
        set {
            flow.store.update(draftId) { record in
                record.attachments = newValue.map { ComposerDraftRecord.Attachment($0) }
            }
            storeRevision &+= 1
            syncFleetUploads()
        }
    }

    public var draftAttachments: [NewTaskDraftAttachment] {
        attachments.map { NewTaskDraftAttachment(item: $0, uploadState: uploadState(for: $0.id)) }
    }

    public func uploadState(for attachmentId: String) -> NewTaskAttachmentUploadState {
        attachmentUploadStates[attachmentId] ?? .idle
    }

    public func addAttachment(_ item: ComposerAttachmentItem) {
        var next = attachments
        next.removeAll { $0.id == item.id }
        next.append(item)
        attachments = next
    }

    public func removeAttachment(id: String) {
        let removedUpload: NewTaskUploadedAttachment?
        if case .uploaded(let uploaded) = attachmentUploadStates[id] {
            removedUpload = uploaded
        } else {
            removedUpload = nil
        }
        uploadTaskBag.remove(for: id)
        uploadGenerations[id] = (uploadGenerations[id] ?? 0) &+ 1
        attachmentUploadStates.removeValue(forKey: id)
        var next = attachments
        next.removeAll { $0.id == id }
        attachments = next
        if let removedUpload {
            scheduleDeleteUploadedAttachment(removedUpload)
        }
    }

    public var workspace: NewTaskWorkspaceSelection {
        get { record?.workspace ?? NewTaskWorkspaceSelection() }
        set {
            guard newValue != record?.workspace else { return }
            flow.store.update(draftId) { $0.workspace = newValue }
            storeRevision &+= 1
        }
    }

    /// Precedence: explicit draft configuration -> project `defaultModelID` -> `store.stickyConfiguration`
    /// (without persistenceMode) -> catalog default or first model (RN `resolveNewTaskModelSelection`).
    public var configuration: ComposerConfiguration? {
        get { resolveConfiguration() }
        set {
            let stored = newValue.map(NewTaskStoredConfiguration.init)
            guard stored != record?.configuration else { return }
            flow.store.update(draftId) { $0.configuration = stored }
            storeRevision &+= 1
        }
    }

    // MARK: - Context & derived state

    public var project: NewTaskProjectOption? {
        record.flatMap { flow.project(for: $0) }
    }

    public var environment: NewTaskEnvironmentOption? {
        record.flatMap { flow.environment(for: $0) }
    }

    var fleetClient: (any GoatCoreNewTaskFleetClient)? {
        flow.client as? any GoatCoreNewTaskFleetClient
    }

    public var fleetTarget: NewTaskFleetTarget? {
        guard let environmentId = record?.environmentId else { return nil }
        return fleetClient?.fleetTarget(environmentId: environmentId)
    }

    public var isFleetDraft: Bool { fleetTarget != nil }

    /// PR #6872 `#6591`: fleet machine New Task drafts send immediately on that machine rather than
    /// deferring to the local outbox; local drafts defer when offline or while attachments are uploading.
    public var isDeliveryDeferred: Bool {
        let hasUploading = attachmentUploadStates.values.contains { state in
            if case .uploading = state { return true }
            return false
        }
        return ComposerSendPresentation.deliveryDeferred(
            phase: isEnvironmentConnected ? .connected : .offline,
            queueCount: 0,
            attachmentUploading: hasUploading,
            isDraft: true,
            isRemoteMachineTarget: isFleetDraft
        )
    }

    /// A draft that could not be read or saved (RN shows the persistence failure; nothing claims it was saved).
    public var persistenceError: String? {
        _ = storeRevision
        return flow.store.lastWriteError
    }

    /// Writes the drafts again after a failed save (the banner's Retry); the error stays until a write succeeds.
    public func retryPersistence() {
        flow.store.retryHydration()
        flow.store.flush()
        syncFromStore()
    }

    /// A fleet draft communicates through its relaying paired host; that host's connection and scopes apply.
    public var transportEnvironment: NewTaskEnvironmentOption? {
        if let target = fleetTarget {
            return flow.context?.environment(target.transportEnvironmentId)
        }
        return environment
    }

    public var isEnvironmentConnected: Bool {
        transportEnvironment?.isConnected ?? false
    }

    public var canOperate: Bool {
        transportEnvironment?.canOperate ?? false
    }

    public var isCloneBlocking: Bool {
        if let project {
            return project.cloneState != .none
        }
        return isCloningHandoff
    }

    public var isCheckingOut: Bool {
        flow.isCheckingOut(draftId)
    }

    public var isInteractionLocked: Bool {
        _ = storeRevision
        // The drafts file could not be read: nothing can be typed until Retry reads it (an edit would not be kept).
        return isSubmitting || isVoiceRecording || isCheckingOut || flow.store.hydrationFailed
    }

    public var environmentModels: NewTaskEnvironmentModels? {
        guard let environmentId = record?.environmentId else { return nil }
        if let direct = flow.context?.modelsByEnvironment[environmentId] {
            return direct
        }
        if let transportId = fleetTarget?.transportEnvironmentId {
            return flow.context?.modelsByEnvironment[transportId]
        }
        return nil
    }

    public var availableModels: [ComposerModelOption] {
        environmentModels?.models ?? []
    }

    public var modelTraits: [String: ComposerModelTraits] {
        environmentModels?.traits ?? [:]
    }

    public var unavailableModelReason: NewTaskUnavailableModelReason? {
        guard isEnvironmentConnected else { return nil }
        if let override = unavailableModelOverride { return override }
        guard let envModels = environmentModels, let config = configuration else { return nil }
        guard !envModels.models.contains(where: { $0.id == config.modelID }) else { return nil }
        if config.modelID.localizedCaseInsensitiveContains("antigravity")
            || config.modelLabel.localizedCaseInsensitiveContains("antigravity") {
            return .antigravityUnavailable
        }
        return .disabledForProject
    }

    public var draftNotice: String? {
        flow.draftNotices[draftId]
    }

    public var supportsAttachmentImport: Bool {
        flow.context?.supportsAttachmentImport ?? false
    }

    public var maxAttachments: Int {
        flow.context?.maxAttachments ?? Self.defaultMaxAttachments
    }

    /// RN `composerAttachmentUploadBlockReason` (`composerAttachmentUploadQueue.ts:86-100`) plus fleet upload gate.
    public var attachmentUploadBlockReason: String? {
        let items = attachments
        guard !items.isEmpty else { return nil }
        for item in items {
            if case .failed = uploadState(for: item.id) {
                return "Retry or remove the failed attachment"
            }
        }
        if fleetTarget != nil {
            for item in items {
                switch uploadState(for: item.id) {
                case .idle, .uploading:
                    return "Uploading attachments…"
                case .uploaded, .failed:
                    continue
                }
            }
        }
        return nil
    }

    /// Visible block reason in RN `setupBlockReason` + `ThreadComposer.sendBlockedReason` order.
    public var sendBlockReason: String? {
        if isCloneBlocking {
            return "Wait for the project clone to finish."
        }
        if isSubmitting {
            return "Starting the thread…"
        }
        if workspace.mode == .worktree && (workspace.branch == nil || project?.isGitRepository == false) {
            return "Choose a base branch before creating a worktree."
        }
        if let attachmentReason = attachmentUploadBlockReason {
            return attachmentReason
        }
        return nil
    }

    public var canSend: Bool {
        guard !draftId.isEmpty,
              let record,
              project != nil,
              !isCloneBlocking,
              !isInteractionLocked,
              (!isEnvironmentConnected || canOperate),
              sendBlockReason == nil,
              configuration != nil,
              (!record.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !record.attachments.isEmpty),
              (!isEnvironmentConnected || unavailableModelReason == nil)
        else { return false }
        return true
    }

    // MARK: - Actions

    public func dismissAlert() {
        alert = nil
    }

    public func dismissNotice() {
        flow.dismissNotice(draftId: draftId)
    }

    public func syncFromStore() {
        storeRevision &+= 1
        syncFleetUploads()
    }

    // MARK: - Model resolution

    private func resolveConfiguration() -> ComposerConfiguration? {
        if let explicit = record?.configuration?.configuration {
            return explicit
        }
        let envModels = environmentModels
        let models = envModels?.models ?? []
        if let defaultModelID = project?.defaultModelID {
            if let option = models.first(where: { $0.id == defaultModelID && !$0.isUnavailable }) {
                return configuration(for: option, traits: envModels?.traits[option.id])
            }
            if envModels == nil {
                return ComposerConfiguration(modelID: defaultModelID, modelLabel: defaultModelID)
            }
        }
        if let sticky = flow.store.stickyConfiguration?.configuration {
            let inherited = withoutPersistence(sticky)
            if envModels == nil || models.contains(where: { $0.id == inherited.modelID && !$0.isUnavailable }) {
                return inherited
            }
        }
        if let preferred = models.first(where: { envModels?.traits[$0.id]?.isDefault == true }) ?? models.first {
            return configuration(for: preferred, traits: envModels?.traits[preferred.id])
        }
        return nil
    }

    private func configuration(for option: ComposerModelOption, traits: ComposerModelTraits?) -> ComposerConfiguration {
        ComposerConfiguration(
            modelID: option.id,
            modelLabel: option.displayName,
            effort: traits?.defaultEffort ?? ComposerConfiguration().effort
        )
    }

    private func withoutPersistence(_ config: ComposerConfiguration) -> ComposerConfiguration {
        var copy = config
        copy.optionSelections.removeAll { $0.id == "persistenceMode" }
        return copy
    }
}
