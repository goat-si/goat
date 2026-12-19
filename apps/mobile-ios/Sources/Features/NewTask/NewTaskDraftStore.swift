import Foundation

public struct NewTaskStoredConfiguration: Codable, Sendable, Equatable {
    private struct Option: Codable, Sendable, Equatable {
        var id: String
        var value: Value
    }
    private enum Value: Codable, Sendable, Equatable {
        case string(String), bool(Bool)
        init(from decoder: any Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let b = try? c.decode(Bool.self) { self = .bool(b) }
            else { self = .string(try c.decode(String.self)) }
        }
        func encode(to encoder: any Encoder) throws {
            var c = encoder.singleValueContainer()
            switch self { case .string(let s): try c.encode(s); case .bool(let b): try c.encode(b) }
        }
    }
    private var modelID: String
    private var modelLabel: String
    private var effort: ReasoningEffortLevel
    private var runtimeMode: ComposerRuntimeMode
    private var interactionMode: ComposerInteractionMode
    private var options: [Option]
    public init(_ c: ComposerConfiguration) {
        modelID = c.modelID; modelLabel = c.modelLabel; effort = c.effort
        runtimeMode = c.runtimeMode; interactionMode = c.interactionMode
        options = c.optionSelections.map { item in
            let value: Value
            switch item.value { case .string(let s): value = .string(s); case .bool(let b): value = .bool(b) }
            return Option(id: item.id, value: value)
        }
    }
    public var configuration: ComposerConfiguration {
        ComposerConfiguration(modelID: modelID, modelLabel: modelLabel, effort: effort, runtimeMode: runtimeMode,
                              interactionMode: interactionMode, optionSelections: options.map { item in
            let value: ProviderOptionValue
            switch item.value { case .string(let s): value = .string(s); case .bool(let b): value = .bool(b) }
            return ProviderOptionSelection(id: item.id, value: value)
        })
    }
    private enum CodingKeys: String, CodingKey { case modelID, modelLabel, effort, runtimeMode, interactionMode; case options = "optionSelections" }
}

public struct NewTaskProjectRef: Codable, Sendable, Equatable, Hashable {
    public var environmentId: String
    public var projectId: String
    public init(environmentId: String, projectId: String) { self.environmentId = environmentId; self.projectId = projectId }
}
public struct NewTaskPendingSubmission: Codable, Sendable, Equatable {
    public var threadId, commandId, messageId: String
    public var createdAt: Date
    public var revision: Int
    /// The message as it went to the outbox. A change beside it (a branch load, the model, the machine) does not make
    /// the draft a new message; only a change to these does (review of #6702, item 4).
    public var submittedText: String?
    public var submittedAttachmentIDs: [String]?
    public init(
        threadId: String, commandId: String, messageId: String, createdAt: Date, revision: Int,
        submittedText: String? = nil, submittedAttachmentIDs: [String]? = nil
    ) {
        self.threadId = threadId; self.commandId = commandId; self.messageId = messageId
        self.createdAt = createdAt; self.revision = revision
        self.submittedText = submittedText; self.submittedAttachmentIDs = submittedAttachmentIDs
    }

    /// Whether `record` still holds the message that was submitted. Older records without the submitted message fall
    /// back to the revision.
    public func isUnchanged(in record: NewTaskDraftRecord) -> Bool {
        guard let submittedText else { return record.revision == revision }
        return record.text == submittedText && record.attachments.map(\.id) == (submittedAttachmentIDs ?? [])
    }
}
public struct NewTaskDraftRecord: Codable, Sendable, Equatable {
    public var draftId: String
    public var text: String
    public var attachments: [ComposerDraftRecord.Attachment]
    public var environmentId: String?
    public var projectId: String?
    public var workspace: NewTaskWorkspaceSelection
    public var configuration: NewTaskStoredConfiguration?
    public var revision: Int
    public var pendingSubmission: NewTaskPendingSubmission?
    public var updatedAt: Date
    public var attachmentItems: [ComposerAttachmentItem] {
        attachments.map { ComposerAttachmentItem(id: $0.id, fileName: $0.fileName, mimeType: $0.mimeType, sizeLabel: $0.sizeLabel, localURI: $0.localURI) }
    }
}

private enum DraftJSON: Codable {
    case object([String: DraftJSON]), array([DraftJSON]), string(String), integer(Int64), unsigned(UInt64), number(Double), bool(Bool), null
    init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) }
        else if let v = try? c.decode(Int64.self) { self = .integer(v) }
        else if let v = try? c.decode(UInt64.self) { self = .unsigned(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode([String: DraftJSON].self) { self = .object(v) }
        else { self = .array(try c.decode([DraftJSON].self)) }
    }
    func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .object(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .integer(let v): try c.encode(v)
        case .unsigned(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .bool(let v): try c.encode(v)
        case .null: try c.encodeNil()
        }
    }
}

public final class NewTaskDraftStore: @unchecked Sendable {
    private struct FileShape: Codable {
        var version: Int
        var drafts: [String: DraftJSON]
        var sticky: NewTaskStoredConfiguration?
        var lastThreadProject: NewTaskProjectRef?
        var quarantine: [String: DraftJSON]?
    }
    private let fileURL: URL
    private let scheduler: ComposerDraftStore.Scheduler
    private let now: @Sendable () -> Date
    private let lock = NSLock()
    private var drafts: [String: NewTaskDraftRecord] = [:]
    private var quarantine: [String: DraftJSON] = [:]
    private var sticky: NewTaskStoredConfiguration?
    private var project: NewTaskProjectRef?
    private var scheduled = false
    private var deletedFolders: Set<String> = []
    private var attachmentError: String?
    private var error: String?
    private var failedHydration = false
    private var discarded: Set<String> = []
    /// The draft file exists but could not be read; writes are refused until `retryHydration()` reads it.
    public var hydrationFailed: Bool { lock.withLock { failedHydration } }
    public static let errorDidChangeNotification = Notification.Name("NewTaskDraftStoreErrorDidChange")
    public static let live = NewTaskDraftStore(fileURL: (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory).appendingPathComponent("new-task-drafts/drafts.json"))
    private var files: DraftAttachmentFiles { .init(attachmentsRoot: fileURL.deletingLastPathComponent().appendingPathComponent("attachments", isDirectory: true)) }
    private static func decoder() -> JSONDecoder { let d = JSONDecoder(); return d }
    private static func encoder() -> JSONEncoder { let e = JSONEncoder(); e.outputFormatting = .sortedKeys; return e }
    public init(fileURL: URL, scheduler: @escaping ComposerDraftStore.Scheduler = ComposerDraftStore.dispatchScheduler, now: @escaping @Sendable () -> Date = Date.init) {
        self.fileURL = fileURL; self.scheduler = scheduler; self.now = now
        do {
            if let shape = try Self.readShape(fileURL) { apply(shape) }
        } catch {
            failedHydration = true
            self.error = "New task drafts could not be read: \(error.localizedDescription)"
        }
    }

    private static func readShape(_ fileURL: URL) throws -> FileShape? {
        guard FileManager.default.fileExists(atPath: fileURL.path) else { return nil }
        let shape = try decoder().decode(FileShape.self, from: Data(contentsOf: fileURL))
        guard shape.version == 1 else { throw CocoaError(.fileReadCorruptFile) }
        return shape
    }

    /// Restores what the file holds; a record this store already has in memory (edited while the file was
    /// unreadable) keeps the in-memory version.
    private func apply(_ shape: FileShape) {
        sticky = sticky ?? shape.sticky
        project = project ?? shape.lastThreadProject
        for (id, raw) in shape.quarantine ?? [:] where quarantine[id] == nil { quarantine[id] = raw }
        for (id, raw) in shape.drafts where drafts[id] == nil {
            do {
                let record = try Self.decoder().decode(NewTaskDraftRecord.self, from: Self.encoder().encode(raw))
                guard record.draftId == id else { throw CocoaError(.fileReadCorruptFile) }
                drafts[id] = record
            } catch { quarantine[id] = raw }
        }
    }

    /// Reads the draft file again after it could not be read (the draft banner's Retry). On success writes are
    /// allowed again and the merged drafts are saved.
    public func retryHydration() {
        let recovered: Bool = lock.withLock {
            guard failedHydration else { return false }
            do {
                if let shape = try Self.readShape(fileURL) { apply(shape) }
                failedHydration = false
                error = nil
                return true
            } catch {
                self.error = "New task drafts could not be read: \(error.localizedDescription)"
                return false
            }
        }
        if recovered { schedule() }
        notify()
    }
    public var lastWriteError: String? { lock.withLock { error ?? attachmentError ?? (quarantine.isEmpty ? nil : "Some new task drafts could not be read and were quarantined.") } }
    public var quarantinedDraftIDs: [String] { lock.withLock { quarantine.keys.sorted() } }
    public func record(_ draftId: String) -> NewTaskDraftRecord? { lock.withLock { drafts[draftId] } }
    public var records: [NewTaskDraftRecord] { lock.withLock { drafts.values.sorted { $0.draftId < $1.draftId } } }
    private func notify() { NotificationCenter.default.post(name: Self.errorDidChangeNotification, object: self) }
    private func schedule() {
        let should = lock.withLock { if scheduled { return false }; scheduled = true; return true }
        if should { scheduler(ComposerDraftStore.debounceSeconds) { [weak self] in self?.flush() } }
    }
    public func update(_ draftId: String, _ mutate: (inout NewTaskDraftRecord) -> Void) {
        // Nothing is written, not even in memory, before the file has been read: a draft made while it was unreadable
        // would shadow the saved one and be saved over it (RN state/use-composer-drafts.ts:1047-1059, 1080-1095).
        let changed: Bool = lock.withLock {
            guard !failedHydration, quarantine[draftId] == nil, !discarded.contains(draftId) else { return false }
            var value = drafts[draftId] ?? NewTaskDraftRecord(draftId: draftId, text: "", attachments: [], environmentId: nil, projectId: nil, workspace: .init(), configuration: nil, revision: 0, pendingSubmission: nil, updatedAt: now())
            let previous = value
            deletedFolders.remove(draftId)
            attachmentError = nil
            mutate(&value)
            value.draftId = draftId
            value.attachments = value.attachmentItems.map { files.durableAttachment($0, key: "draft-task:\(draftId)", previous: previous.attachments) { attachmentError = $0 } }
            if value.text != previous.text || value.attachments != previous.attachments || value.environmentId != previous.environmentId || value.projectId != previous.projectId || value.workspace != previous.workspace || value.configuration != previous.configuration {
                value.revision = previous.revision + 1; value.updatedAt = now()
            } else { value.revision = previous.revision }
            drafts[draftId] = value
            return true
        }
        guard changed else { notify(); return }
        schedule(); notify()
    }
    public func retarget(_ draftId: String, environmentId: String, projectId: String) {
        update(draftId) { $0.environmentId = environmentId; $0.projectId = projectId; $0.workspace = .init() }
    }
    public func beginSubmission(_ draftId: String, threadId: String, commandId: String, messageId: String, createdAt: Date) throws -> NewTaskPendingSubmission {
        let result: NewTaskPendingSubmission = try lock.withLock {
            guard var record = drafts[draftId] else { throw CocoaError(.fileNoSuchFile) }
            let before = record
            let pending = NewTaskPendingSubmission(
                threadId: threadId, commandId: commandId, messageId: messageId, createdAt: createdAt, revision: record.revision,
                submittedText: record.text, submittedAttachmentIDs: record.attachments.map(\.id)
            )
            record.pendingSubmission = pending; drafts[draftId] = record
            do { try writeLocked() } catch { drafts[draftId] = before; throw error }
            return pending
        }
        notify(); return result
    }
    /// Marks a committed first message done: removes the draft when nothing changed since, else keeps the newer edits
    /// and drops the pending submission. Returns false when that could not be saved (the submission stays pending).
    @discardableResult
    public func completeSubmission(_ draftId: String, messageId: String) -> Bool {
        let saved: Bool = lock.withLock {
            guard var record = drafts[draftId], let pending = record.pendingSubmission, pending.messageId == messageId else { return true }
            let old = record
            let remove = pending.isUnchanged(in: record)
            if remove { drafts.removeValue(forKey: draftId) } else { record.pendingSubmission = nil; drafts[draftId] = record }
            do { try writeLocked(); if remove { files.removeAttachmentFolder(key: "draft-task:\(draftId)") }; return true }
            catch { drafts[draftId] = old; return false }
        }
        notify()
        return saved
    }
    public func remove(_ draftId: String) {
        let removed: Bool = lock.withLock {
            guard !failedHydration else { return false }
            // Discard is final: nothing that finishes later (a branch load, an attachment import, a route remount) can
            // recreate the draft in this session (review of #6702, item 3).
            discarded.insert(draftId)
            if drafts.removeValue(forKey: draftId) != nil { deletedFolders.insert(draftId) }
            return true
        }
        // Written at once, so a relaunch right after Discard does not bring it back.
        if removed { try? flushNow() }
    }
    public var stickyConfiguration: NewTaskStoredConfiguration? { lock.withLock { sticky } }
    public func setStickyConfiguration(_ c: NewTaskStoredConfiguration?) {
        guard lock.withLock({ () -> Bool in guard !failedHydration else { return false }; sticky = c; return true }) else { return }
        schedule()
    }
    public var lastThreadProject: NewTaskProjectRef? { lock.withLock { project } }
    public func setLastThreadProject(_ p: NewTaskProjectRef?) {
        guard lock.withLock({ () -> Bool in guard !failedHydration else { return false }; project = p; return true }) else { return }
        schedule()
    }
    private func writeLocked() throws {
        scheduled = false
        do {
            guard !failedHydration else { throw CocoaError(.fileReadCorruptFile) }
            var raw: [String: DraftJSON] = [:]
            for (id, record) in drafts { raw[id] = try Self.decoder().decode(DraftJSON.self, from: Self.encoder().encode(record)) }
            let shape = FileShape(version: 1, drafts: raw, sticky: sticky, lastThreadProject: project, quarantine: quarantine.isEmpty ? nil : quarantine)
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Self.encoder().encode(shape).write(to: fileURL, options: .atomic)
            error = nil
            for id in deletedFolders { files.removeAttachmentFolder(key: "draft-task:\(id)") }
            deletedFolders.removeAll()
            for (id, record) in drafts where record.pendingSubmission == nil {
                files.pruneAttachmentDirectories(key: "draft-task:\(id)", keeping: Set(record.attachments.map(\.id)))
            }
        } catch { self.error = "New task drafts could not be saved: \(error.localizedDescription)"; throw error }
    }
    public func flush() { try? flushNow() }
    public func flushNow() throws {
        do { try lock.withLock { try writeLocked() }; notify() }
        catch { notify(); throw error }
    }
}
