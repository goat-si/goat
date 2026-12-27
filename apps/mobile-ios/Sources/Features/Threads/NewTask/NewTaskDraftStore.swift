import Foundation

public struct NewTaskStoredConfiguration: Codable, Sendable, Equatable {
    private struct Option: Codable, Sendable, Equatable { var id: String; var value: Value }
    private enum Value: Codable, Sendable, Equatable {
        case string(String), bool(Bool)
        init(from decoder: any Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let b = try? c.decode(Bool.self) { self = .bool(b) } else { self = .string(try c.decode(String.self)) }
        }
        func encode(to encoder: any Encoder) throws {
            var c = encoder.singleValueContainer()
            switch self { case .string(let s): try c.encode(s); case .bool(let b): try c.encode(b) }
        }
    }
    private var modelID, modelLabel: String
    /// The account the person picked. Nil in drafts of earlier builds.
    private var providerInstanceID: String?
    private var effort: ReasoningEffortLevel
    private var runtimeMode: ComposerRuntimeMode
    private var interactionMode: ComposerInteractionMode
    private var options: [Option]
    private enum CodingKeys: String, CodingKey { case modelID, modelLabel, providerInstanceID, effort, runtimeMode, interactionMode; case options = "optionSelections" }

    public init(_ c: ComposerConfiguration) {
        modelID = c.modelID; modelLabel = c.modelLabel; providerInstanceID = c.providerInstanceID; effort = c.effort; runtimeMode = c.runtimeMode; interactionMode = c.interactionMode
        options = c.optionSelections.map { item in
            let v: Value = switch item.value { case .string(let s): .string(s); case .bool(let b): .bool(b) }
            return Option(id: item.id, value: v)
        }
    }
    public var configuration: ComposerConfiguration {
        ComposerConfiguration(modelID: modelID, modelLabel: modelLabel, providerInstanceID: providerInstanceID, effort: effort, runtimeMode: runtimeMode, interactionMode: interactionMode,
                              optionSelections: options.map { item in
                                  let v: ProviderOptionValue = switch item.value { case .string(let s): .string(s); case .bool(let b): .bool(b) }
                                  return ProviderOptionSelection(id: item.id, value: v)
                              })
    }
}

public struct NewTaskProjectRef: Codable, Sendable, Equatable, Hashable {
    public var environmentId, projectId: String
    public init(environmentId: String, projectId: String) { self.environmentId = environmentId; self.projectId = projectId }
}

/// Where and how a draft was going to start when it was sent.
struct NewTaskSubmittedSettings: Codable, Sendable, Equatable {
    var environmentId, projectId: String?
    var workspace: NewTaskWorkspaceSelection
    var configuration: NewTaskStoredConfiguration?

    init(_ record: NewTaskDraftRecord) {
        environmentId = record.environmentId; projectId = record.projectId
        workspace = record.workspace; configuration = record.configuration
    }
}

public struct NewTaskPendingSubmission: Codable, Sendable, Equatable {
    public var threadId, commandId, messageId: String
    public var createdAt: Date
    public var revision: Int
    public var submittedText: String?
    public var submittedAttachmentIDs: [String]?
    /// The start_thread parameters exactly as they went out, with the IDs of the uploaded files. Nil until they do, and
    /// after a restart when they held a key.
    public var startParams: String?
    /// The computer they went to. The draft may be moved to another one afterwards.
    var startEnvironmentID: String?
    var submittedSettings: NewTaskSubmittedSettings?
    public init(threadId: String, commandId: String, messageId: String, createdAt: Date, revision: Int, submittedText: String? = nil, submittedAttachmentIDs: [String]? = nil) {
        self.threadId = threadId; self.commandId = commandId; self.messageId = messageId; self.createdAt = createdAt
        self.revision = revision; self.submittedText = submittedText; self.submittedAttachmentIDs = submittedAttachmentIDs
    }
    public func isUnchanged(in record: NewTaskDraftRecord) -> Bool {
        LiveGoatCoreClient.normalizeNewTaskDraft(
            NewTaskDraftNormalizationRequest(draftID: record.draftId, text: record.text, attachmentIDs: record.attachments.map(\.id), revision: record.revision, pendingSubmission: self)
        ).submissionUnchanged
    }
    func hasOtherSettings(than record: NewTaskDraftRecord) -> Bool {
        guard var before = submittedSettings else { return false }
        let now = NewTaskSubmittedSettings(record)
        // The app fills in the current branch by itself once it is loaded, as long as the person chose no workspace.
        if before.workspace.branch == nil, before.workspace.mode == now.workspace.mode, record.workspaceFollowsProject == true {
            before.workspace = now.workspace
        }
        return before != now
    }
}

public struct NewTaskDraftRecord: Codable, Sendable, Equatable {
    public var draftId, text: String
    public var attachments: [ComposerDraftRecord.Attachment]
    public var environmentId, projectId: String?
    public var workspace: NewTaskWorkspaceSelection
    public var configuration: NewTaskStoredConfiguration?
    public var revision: Int
    public var pendingSubmission: NewTaskPendingSubmission?
    public var updatedAt: Date
    /// True while the person has not chosen a workspace, so the project's default decides it. Nil in a draft from an
    /// earlier build, which keeps the workspace it shows.
    public var workspaceFollowsProject: Bool?
    public var attachmentItems: [ComposerAttachmentItem] {
        attachments.map { ComposerAttachmentItem(id: $0.id, fileName: $0.fileName, mimeType: $0.mimeType, sizeLabel: $0.sizeLabel, localURI: $0.localURI) }
    }
}

private enum DraftJSON: Codable {
    case object([String: DraftJSON]), array([DraftJSON]), string(String), integer(Int64), unsigned(UInt64), number(Double), bool(Bool), null
    init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null } else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) } else if let v = try? c.decode(Int64.self) { self = .integer(v) }
        else if let v = try? c.decode(UInt64.self) { self = .unsigned(v) } else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode([String: DraftJSON].self) { self = .object(v) } else { self = .array(try c.decode([DraftJSON].self)) }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .object(let v): try c.encode(v); case .array(let v): try c.encode(v); case .string(let v): try c.encode(v)
        case .integer(let v): try c.encode(v); case .unsigned(let v): try c.encode(v); case .number(let v): try c.encode(v)
        case .bool(let v): try c.encode(v); case .null: try c.encodeNil()
        }
    }
}

public final class NewTaskDraftStore: @unchecked Sendable {
    private struct FileShape: Codable {
        var version: Int; var drafts: [String: DraftJSON]; var sticky: NewTaskStoredConfiguration?
        var lastThreadProject: NewTaskProjectRef?; var quarantine: [String: DraftJSON]?
    }
    public static let errorDidChangeNotification = Notification.Name("NewTaskDraftStoreErrorDidChange")
    public static let live = NewTaskDraftStore(
        fileURL: (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory).appendingPathComponent("new-task-drafts/drafts.json")
    )

    private let fileURL: URL; private let scheduler: ComposerDraftStore.Scheduler; private let now: @Sendable () -> Date
    private let lock = NSLock()
    private var drafts: [String: NewTaskDraftRecord] = [:]; private var quarantine: [String: DraftJSON] = [:]
    private var sticky: NewTaskStoredConfiguration?; private var project: NewTaskProjectRef?
    private var scheduled = false, failedHydration = false, writesPaused = false
    private var deletedFolders: Set<String> = [], discarded: Set<String> = []
    // Kept as source text, so a change of language also changes an error that is still shown.
    private var attachmentError, error: GoatL10nSourceText?

    public var hydrationFailed: Bool { lock.withLock { failedHydration } }
    public var lastWriteError: String? {
        let current: GoatL10nSourceText? = lock.withLock {
            if let known = error ?? attachmentError { return known }
            return quarantine.isEmpty ? nil : "Some new task drafts could not be read and were quarantined."
        }
        return current.map { GoatL10n.sourceText($0) }
    }
    public var quarantinedDraftIDs: [String] { lock.withLock { quarantine.keys.sorted() } }
    public var records: [NewTaskDraftRecord] { lock.withLock { drafts.values.sorted { $0.draftId < $1.draftId } } }
    public var stickyConfiguration: NewTaskStoredConfiguration? { lock.withLock { sticky } }
    public var lastThreadProject: NewTaskProjectRef? { lock.withLock { project } }
    private var files: DraftAttachmentFiles { .init(attachmentsRoot: fileURL.deletingLastPathComponent().appendingPathComponent("attachments", isDirectory: true)) }
    private static func encoder() -> JSONEncoder { let e = JSONEncoder(); e.outputFormatting = .sortedKeys; return e }

    public init(fileURL: URL, scheduler: @escaping ComposerDraftStore.Scheduler = ComposerDraftStore.dispatchScheduler, now: @escaping @Sendable () -> Date = Date.init) {
        self.fileURL = fileURL; self.scheduler = scheduler; self.now = now
        do { if let shape = try Self.readShape(fileURL) { apply(shape) } }
        catch { failedHydration = true; self.error = "New task drafts could not be read: \(error.localizedDescription)" }
        // An earlier build may have written a key. Saving once takes it out of the file.
        let texts = drafts.values.flatMap { [$0.text, $0.pendingSubmission?.submittedText ?? ""] }
        if texts.contains(where: { ComposerSecretScanner.redactedForStorage($0) != $0 }) { schedule() }
    }

    private static func readShape(_ url: URL) throws -> FileShape? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let shape = try JSONDecoder().decode(FileShape.self, from: Data(contentsOf: url))
        guard shape.version == 1 else { throw CocoaError(.fileReadCorruptFile) }
        return shape
    }

    private func apply(_ shape: FileShape) {
        sticky = sticky ?? shape.sticky; project = project ?? shape.lastThreadProject
        for (id, raw) in shape.quarantine ?? [:] where quarantine[id] == nil { quarantine[id] = raw }
        let docsURI = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.absoluteString
        for (id, raw) in shape.drafts where drafts[id] == nil {
            do {
                var rec = try JSONDecoder().decode(NewTaskDraftRecord.self, from: Self.encoder().encode(raw))
                guard rec.draftId == id else { throw CocoaError(.fileReadCorruptFile) }
                if let docsURI {
                    rec.attachments = rec.attachments.map { att in
                        let uri = ComposerDraftStore.rebaseAttachmentPath(att.localURI, currentDocumentsURI: docsURI)
                        return ComposerDraftRecord.Attachment(ComposerAttachmentItem(id: att.id, fileName: att.fileName, mimeType: att.mimeType, sizeLabel: att.sizeLabel, localURI: uri), localURI: uri)
                    }
                }
                drafts[id] = rec
            } catch { quarantine[id] = raw }
        }
    }

    public func retryHydration() {
        let ok: Bool = lock.withLock {
            guard failedHydration else { return false }
            do { if let shape = try Self.readShape(fileURL) { apply(shape) }; failedHydration = false; error = nil; return true }
            catch { self.error = "New task drafts could not be read: \(error.localizedDescription)"; return false }
        }
        if ok { schedule() }; notify()
    }

    public func record(_ draftId: String) -> NewTaskDraftRecord? { lock.withLock { drafts[draftId] } }
    private func notify() { NotificationCenter.default.post(name: Self.errorDidChangeNotification, object: self) }
    private func schedule() {
        guard lock.withLock({ guard !scheduled else { return false }; scheduled = true; return true }) else { return }
        scheduler(ComposerDraftStore.debounceSeconds) { [weak self] in self?.flush() }
    }

    /// `keepsProjectDefault` is for changes the person did not make: any other new workspace is their own choice.
    public func update(_ draftId: String, keepsProjectDefault: Bool = false, _ mutate: (inout NewTaskDraftRecord) -> Void) {
        let changed: Bool = lock.withLock {
            guard !failedHydration, quarantine[draftId] == nil, !discarded.contains(draftId) else { return false }
            var value = drafts[draftId] ?? NewTaskDraftRecord(draftId: draftId, text: "", attachments: [], environmentId: nil, projectId: nil, workspace: .init(), configuration: nil, revision: 0, pendingSubmission: nil, updatedAt: now())
            let prev = value; deletedFolders.remove(draftId); attachmentError = nil
            let isNew = drafts[draftId] == nil
            mutate(&value); value.draftId = draftId
            if isNew { value.workspaceFollowsProject = value.workspace == .init() }
            else if !keepsProjectDefault, value.workspace != prev.workspace { value.workspaceFollowsProject = false }
            value.attachments = value.attachmentItems.map { files.durableAttachment($0, key: "draft-task:\(draftId)", previous: prev.attachments) { attachmentError = $0 } }
            let dirty = value.text != prev.text || value.attachments != prev.attachments || value.environmentId != prev.environmentId
                || value.projectId != prev.projectId || value.workspace != prev.workspace || value.configuration != prev.configuration
            value.revision = dirty ? prev.revision + 1 : prev.revision; if dirty { value.updatedAt = now() }
            drafts[draftId] = value; return true
        }
        if changed { schedule() }; notify()
    }

    public func retarget(_ draftId: String, environmentId: String, projectId: String) {
        update(draftId, keepsProjectDefault: true) {
            $0.environmentId = environmentId; $0.projectId = projectId
            $0.workspace = .init(); $0.workspaceFollowsProject = true
        }
    }

    public func beginSubmission(_ draftId: String, threadId: String, commandId: String, messageId: String, createdAt: Date) throws -> NewTaskPendingSubmission {
        let pending: NewTaskPendingSubmission = try lock.withLock {
            guard var rec = drafts[draftId] else { throw CocoaError(.fileNoSuchFile) }
            let before = rec
            var p = NewTaskPendingSubmission(threadId: threadId, commandId: commandId, messageId: messageId, createdAt: createdAt, revision: rec.revision, submittedText: rec.text, submittedAttachmentIDs: rec.attachments.map(\.id))
            p.submittedSettings = NewTaskSubmittedSettings(rec)
            rec.pendingSubmission = p; drafts[draftId] = rec
            do { try writeLocked() } catch { drafts[draftId] = before; throw error }
            return p
        }
        notify(); return pending
    }

    /// Keeps what is about to be sent, so that a lost answer can be settled by sending the same request again.
    func recordStart(_ draftId: String, messageId: String, params: String, environmentID: String) throws {
        try lock.withLock {
            guard var rec = drafts[draftId], rec.pendingSubmission?.messageId == messageId else { return }
            let before = rec
            rec.pendingSubmission?.startParams = params; rec.pendingSubmission?.startEnvironmentID = environmentID; drafts[draftId] = rec
            do { try writeLocked() } catch { drafts[draftId] = before; throw error }
        }
    }

    /// The task did not start: the draft is an ordinary one again, and its next send gets new IDs.
    func abandonSubmission(_ draftId: String, messageId: String) {
        lock.withLock {
            guard var rec = drafts[draftId], rec.pendingSubmission?.messageId == messageId else { return }
            rec.pendingSubmission = nil; drafts[draftId] = rec
            try? writeLocked()
        }
        notify()
    }

    @discardableResult
    public func completeSubmission(_ draftId: String, messageId: String) -> Bool {
        let saved: Bool = lock.withLock {
            guard var rec = drafts[draftId], let p = rec.pendingSubmission, p.messageId == messageId else { return true }
            let old = rec; let remove = p.isUnchanged(in: rec)
            if remove { drafts.removeValue(forKey: draftId) } else { rec.pendingSubmission = nil; drafts[draftId] = rec }
            do { try writeLocked(); if remove { files.removeAttachmentFolder(key: "draft-task:\(draftId)") }; return true }
            catch { drafts[draftId] = old; return false }
        }
        notify(); return saved
    }

    public func remove(_ draftId: String) {
        if lock.withLock({ guard !failedHydration else { return false }; discarded.insert(draftId); if drafts.removeValue(forKey: draftId) != nil { deletedFolders.insert(draftId) }; return true }) { try? flushNow() }
    }
    public func setStickyConfiguration(_ c: NewTaskStoredConfiguration?) { if lock.withLock({ guard !failedHydration else { return false }; sticky = c; return true }) { schedule() } }
    public func setLastThreadProject(_ p: NewTaskProjectRef?) { if lock.withLock({ guard !failedHydration else { return false }; project = p; return true }) { schedule() } }

    private func writeLocked() throws {
        scheduled = false
        if writesPaused { return }
        do {
            guard !failedHydration else { throw CocoaError(.fileReadCorruptFile) }
            // The file never holds a key. The draft in memory keeps what the person typed.
            let raw = try drafts.mapValues { draft in
                var stored = draft
                stored.text = ComposerSecretScanner.redactedForStorage(draft.text)
                // Cleaned the same way, so a sent draft still equals its submission after a restart.
                stored.pendingSubmission?.submittedText = draft.pendingSubmission?.submittedText.map(ComposerSecretScanner.redactedForStorage)
                // The saved request must stay as it was sent, so with a key in it only the memory keeps it.
                if stored.pendingSubmission?.submittedText != draft.pendingSubmission?.submittedText { stored.pendingSubmission?.startParams = nil }
                return try JSONDecoder().decode(DraftJSON.self, from: Self.encoder().encode(stored))
            }
            let shape = FileShape(version: 1, drafts: raw, sticky: sticky, lastThreadProject: project, quarantine: quarantine.isEmpty ? nil : quarantine)
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Self.encoder().encode(shape).write(to: fileURL, options: .atomic); error = nil
            for id in deletedFolders { files.removeAttachmentFolder(key: "draft-task:\(id)") }; deletedFolders.removeAll()
            for (id, rec) in drafts where rec.pendingSubmission == nil { files.pruneAttachmentDirectories(key: "draft-task:\(id)", keeping: Set(rec.attachments.map(\.id))) }
        } catch { self.error = "New task drafts could not be saved: \(error.localizedDescription)"; throw error }
    }

    public func flush() { try? flushNow() }

    /// The file belongs to the caller until `reloadAndResumeWrites` (the end of Demo Mode).
    func pauseWrites() { lock.withLock { writesPaused = true } }

    /// Forgets what is in memory and reads the file again.
    func reloadAndResumeWrites() {
        lock.withLock {
            drafts = [:]; quarantine = [:]; sticky = nil; project = nil; deletedFolders = []; discarded = []
            scheduled = false; failedHydration = false; attachmentError = nil; error = nil
            do { if let shape = try Self.readShape(fileURL) { apply(shape) } }
            catch { failedHydration = true; self.error = "New task drafts could not be read: \(error.localizedDescription)" }
            writesPaused = false
        }
        notify()
    }
    public func flushNow() throws { do { try lock.withLock { try writeLocked() }; notify() } catch { notify(); throw error } }
}
