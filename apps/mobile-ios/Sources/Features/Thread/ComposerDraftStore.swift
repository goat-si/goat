import Foundation

/// One persisted composer draft. RN keeps text and attachments per thread (use-composer-drafts.ts:342-352,403-417);
/// the caret is not persisted there either.
public struct ComposerDraftRecord: Codable, Sendable, Equatable {
    public struct Attachment: Codable, Sendable, Equatable {
        public let id: String
        public let fileName: String
        public let mimeType: String
        public let sizeLabel: String
        public let localURI: String

        init(_ item: ComposerAttachmentItem, localURI: String? = nil) {
            id = item.id
            fileName = item.fileName
            mimeType = item.mimeType
            sizeLabel = item.sizeLabel
            self.localURI = localURI ?? item.localURI
        }
    }

    public let text: String
    public let attachments: [Attachment]
    public let updatedAt: Date

    public var attachmentItems: [ComposerAttachmentItem] {
        attachments.map {
            ComposerAttachmentItem(id: $0.id, fileName: $0.fileName, mimeType: $0.mimeType, sizeLabel: $0.sizeLabel, localURI: $0.localURI)
        }
    }
}

/// File-backed composer draft store: `composer-drafts/drafts.json` (schema v1), loaded once at init so it is
/// hydrated before any write, writes debounced 200 ms, atomic and serialized, last value per key wins
/// (RN use-composer-drafts.ts:109-112,685-756). An unreadable existing file is never overwritten.
public final class ComposerDraftStore: @unchecked Sendable {
    public typealias Scheduler = @Sendable (_ delay: TimeInterval, _ work: @escaping @Sendable () -> Void) -> Void

    public static let debounceSeconds: TimeInterval = 0.2
    public static let schemaVersion = 1

    /// The app's store under Application Support.
    public static let live = ComposerDraftStore(
        fileURL: (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory)
            .appendingPathComponent("composer-drafts/drafts.json")
    )

    private struct FileShape: Codable {
        var version: Int
        var drafts: [String: ComposerDraftRecord]
    }

    private let fileURL: URL
    private let scheduler: Scheduler
    let notificationCenter: NotificationCenter
    private let lock = NSLock()
    private var drafts: [String: ComposerDraftRecord] = [:]
    private var writeScheduled = false
    private var needsWriteRetry = false
    private var _lastWriteError: String?
    private var _attachmentError: String?
    /// Attachment ids an in-flight send or a queued outbox entry still reads, per key (counted); never pruned.
    private var pinnedAttachmentIDs: [String: [String: Int]] = [:]
    public let hydrationFailed: Bool

    public init(
        fileURL: URL,
        scheduler: @escaping Scheduler = ComposerDraftStore.dispatchScheduler,
        notificationCenter: NotificationCenter = .default
    ) {
        self.fileURL = fileURL
        self.scheduler = scheduler
        self.notificationCenter = notificationCenter
        var failed = false
        if FileManager.default.fileExists(atPath: fileURL.path) {
            do {
                let data = try Data(contentsOf: fileURL)
                let decoder = JSONDecoder()
                decoder.dateDecodingStrategy = .iso8601
                drafts = try decoder.decode(FileShape.self, from: data).drafts
            } catch {
                failed = true
                _lastWriteError = "Composer drafts could not be read: \(error.localizedDescription)"
            }
        }
        hydrationFailed = failed
    }

    public static let dispatchScheduler: Scheduler = { delay, work in
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + delay, execute: work)
    }

    /// Environment + thread scope, so the same thread id on another machine never shares a draft.
    public static func key(environmentID: String?, threadID: String) -> String {
        "\(environmentID ?? "default")::\(threadID)"
    }

    /// The latest read, write or attachment-copy failure; nil once saving works again.
    public var lastWriteError: String? { lock.withLock { _lastWriteError ?? _attachmentError } }

    /// Posted (object: the store) whenever lastWriteError may have changed, from any thread.
    public static let errorDidChangeNotification = Notification.Name("ComposerDraftStoreErrorDidChange")
    /// Posted (object: the store, userInfo: `[draftKeyUserInfoKey: key]`) when an external surface
    /// (such as Terminal's "Attach output") appends to a thread's draft.
    public static let draftDidChangeNotification = Notification.Name("ComposerDraftStoreDraftDidChange")
    public static let draftKeyUserInfoKey = "draftKey"

    private func postErrorChange() {
        notificationCenter.post(name: Self.errorDidChangeNotification, object: self)
    }

    func postDraftChange(for key: String) {
        notificationCenter.post(
            name: Self.draftDidChangeNotification,
            object: self,
            userInfo: [Self.draftKeyUserInfoKey: key]
        )
    }

    public func draft(for key: String) -> ComposerDraftRecord? {
        lock.withLock { drafts[key] }
    }

    /// An empty draft removes the record (a sent message clears it, RN use-thread-composer-state.ts:847-877).
    /// `pruneUnlisted` false keeps saved copies the new attachment list no longer names (the caller does not yet
    /// know which ones an outbox entry reads).
    public func setDraft(
        _ text: String,
        attachments: [ComposerAttachmentItem],
        for key: String,
        now: Date = Date(),
        pruneUnlisted: Bool = true
    ) {
        let shouldSchedule = lock.withLock { () -> Bool in
            if text.isEmpty && attachments.isEmpty {
                let removed = drafts.removeValue(forKey: key) != nil
                if pruneUnlisted {
                    pruneAttachmentDirectories(key: key, keeping: [])
                }
                guard removed else { return false }
            } else {
                let previous = drafts[key]?.attachments ?? []
                _attachmentError = nil
                drafts[key] = ComposerDraftRecord(
                    text: text,
                    attachments: attachments.map { durableAttachment($0, key: key, previous: previous) },
                    updatedAt: now
                )
                if pruneUnlisted {
                    pruneAttachmentDirectories(key: key, keeping: Set(attachments.map(\.id)))
                }
            }
            guard !writeScheduled else { return false }
            writeScheduled = true
            return true
        }
        if shouldSchedule {
            scheduler(Self.debounceSeconds) { [weak self] in self?.flush() }
        }
        postErrorChange()
    }

    /// Writes a durable UTF-8 file attachment and appends it to `key`'s draft without disturbing existing text.
    func appendDurableTextAttachment(
        id: String,
        fileName: String,
        mimeType: String,
        data: Data,
        for key: String,
        now: Date
    ) throws -> ComposerAttachmentItem {
        let (item, shouldSchedule) = try lock.withLock { () -> (ComposerAttachmentItem, Bool) in
            let existing = drafts[key]
            let existingAttachments = existing?.attachments ?? []
            guard existingAttachments.count < ComposerAttachmentMenuModel.maxAttachments else {
                throw ComposerTerminalOutputError.attachmentLimitReached(max: ComposerAttachmentMenuModel.maxAttachments)
            }
            let directory = keyDirectory(key).appendingPathComponent(safeComponent(id), isDirectory: true)
            let target = directory.appendingPathComponent(fileName)
            do {
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                try data.write(to: target, options: .atomic)
            } catch {
                throw ComposerTerminalOutputError.writeFailed(error.localizedDescription)
            }
            let item = ComposerAttachmentItem(
                id: id,
                fileName: fileName,
                mimeType: mimeType,
                sizeLabel: StorageCacheBreakdown.formatBytes(Int64(data.count)),
                localURI: target.absoluteString
            )
            var updated = existingAttachments
            updated.append(ComposerDraftRecord.Attachment(item, localURI: target.absoluteString))
            drafts[key] = ComposerDraftRecord(
                text: existing?.text ?? "",
                attachments: updated,
                updatedAt: now
            )
            let schedule: Bool
            if !writeScheduled {
                writeScheduled = true
                schedule = true
            } else {
                schedule = false
            }
            return (item, schedule)
        }
        if shouldSchedule {
            scheduler(Self.debounceSeconds) { [weak self] in self?.flush() }
        }
        postDraftChange(for: key)
        return item
    }

    private var attachmentsRoot: URL {
        fileURL.deletingLastPathComponent().appendingPathComponent("attachments", isDirectory: true)
    }

    private func safeComponent(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? String(value.hashValue)
    }

    private func keyDirectory(_ key: String) -> URL {
        attachmentsRoot.appendingPathComponent(safeComponent(key), isDirectory: true)
    }

    /// Staged files live in a purgeable cache, so a saved draft keeps its own copy next to drafts.json.
    /// Caller holds the lock.
    private func durableAttachment(
        _ item: ComposerAttachmentItem,
        key: String,
        previous: [ComposerDraftRecord.Attachment]
    ) -> ComposerDraftRecord.Attachment {
        if let prior = previous.first(where: { $0.id == item.id }),
           let priorURL = URL(string: prior.localURI), priorURL.isFileURL,
           FileManager.default.fileExists(atPath: priorURL.path) {
            return prior
        }
        guard let source = URL(string: item.localURI), source.isFileURL,
              FileManager.default.fileExists(atPath: source.path) else {
            return ComposerDraftRecord.Attachment(item)
        }
        let directory = keyDirectory(key).appendingPathComponent(safeComponent(item.id), isDirectory: true)
        let target = directory.appendingPathComponent(source.lastPathComponent)
        guard source.standardizedFileURL != target.standardizedFileURL else { return ComposerDraftRecord.Attachment(item) }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: target.path) {
                try FileManager.default.removeItem(at: target)
            }
            try FileManager.default.copyItem(at: source, to: target)
            return ComposerDraftRecord.Attachment(item, localURI: target.absoluteString)
        } catch {
            _attachmentError = "A draft attachment could not be saved: \(error.localizedDescription)"
            return ComposerDraftRecord.Attachment(item)
        }
    }

    /// Caller holds the lock.
    private func pruneAttachmentDirectories(key: String, keeping ids: Set<String>) {
        let directory = keyDirectory(key)
        guard let entries = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return }
        let pinned = Set((pinnedAttachmentIDs[key] ?? [:]).keys)
        let keep = Set(ids.union(pinned).map(safeComponent))
        for entry in entries where !keep.contains(entry) {
            try? FileManager.default.removeItem(at: directory.appendingPathComponent(entry))
        }
        removeEmptyKeyDirectory(key)
    }

    /// Caller holds the lock.
    private func removeEmptyKeyDirectory(_ key: String) {
        let directory = keyDirectory(key)
        if let remaining = try? FileManager.default.contentsOfDirectory(atPath: directory.path), remaining.isEmpty {
            try? FileManager.default.removeItem(at: directory)
        }
    }

    /// Keeps these attachments' saved copies while a send or an outbox entry reads them (RN defers attachment cleanup
    /// until the write confirms, `use-thread-composer-state.ts:847-877`). Balanced by `unpinAttachments`.
    public func pinAttachments(_ ids: [String], for key: String) {
        guard !ids.isEmpty else { return }
        lock.withLock {
            for id in ids { pinnedAttachmentIDs[key, default: [:]][id, default: 0] += 1 }
        }
    }

    public func unpinAttachments(_ ids: [String], for key: String) {
        guard !ids.isEmpty else { return }
        lock.withLock {
            var released: [String] = []
            for id in ids {
                guard let count = pinnedAttachmentIDs[key]?[id] else { continue }
                if count > 1 {
                    pinnedAttachmentIDs[key]?[id] = count - 1
                } else {
                    pinnedAttachmentIDs[key]?[id] = nil
                    released.append(id)
                }
            }
            if pinnedAttachmentIDs[key]?.isEmpty == true { pinnedAttachmentIDs[key] = nil }
            guard !released.isEmpty else { return }
            let draftIDs = Set((drafts[key]?.attachments ?? []).map(\.id))
            let directory = keyDirectory(key)
            for id in released where !draftIDs.contains(id) {
                try? FileManager.default.removeItem(at: directory.appendingPathComponent(safeComponent(id)))
            }
            removeEmptyKeyDirectory(key)
        }
    }

    /// Flushes only when a debounced write is pending or a previous write failed (RN `use-composer-drafts.ts:1009-1025`).
    public func flushIfPending() {
        let shouldFlush = lock.withLock { writeScheduled || needsWriteRetry }
        guard shouldFlush else { return }
        flush()
    }

    /// Writes the current map now (debounce fire, app leaving the foreground, tests).
    public func flush() {
        lock.withLock {
            writeScheduled = false
            guard !hydrationFailed else {
                needsWriteRetry = false
                _lastWriteError = "Composer drafts were not saved because the existing drafts file could not be read."
                return
            }
            do {
                try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                let encoder = JSONEncoder()
                encoder.dateEncodingStrategy = .iso8601
                encoder.outputFormatting = [.sortedKeys]
                try encoder.encode(FileShape(version: Self.schemaVersion, drafts: drafts)).write(to: fileURL, options: .atomic)
                needsWriteRetry = false
                _lastWriteError = nil
            } catch {
                needsWriteRetry = true
                _lastWriteError = "Composer drafts could not be saved: \(error.localizedDescription)"
            }
        }
        postErrorChange()
    }
}
