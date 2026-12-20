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
    private let backgroundIO: Bool
    private let ioQueue: DispatchQueue
    let notificationCenter: NotificationCenter
    private let lock = NSLock()
    private var drafts: [String: ComposerDraftRecord] = [:]
    private var writeScheduled = false
    private var needsWriteRetry = false
    private var pendingFlushAfterHydration = false
    private var isHydrated = false
    private var touchedKeysBeforeHydration: Set<String> = []
    private var _hydrationFailed = false
    private var _lastWriteError: String?
    private var _attachmentError: String?
    /// Attachment ids an in-flight send or a queued outbox entry still reads, per key (counted); never pruned.
    private var pinnedAttachmentIDs: [String: [String: Int]] = [:]
    public var hydrationFailed: Bool { lock.withLock { _hydrationFailed } }

    /// Production convenience initializer (used by `.live`) that keeps all disk hydration, attachment copying,
    /// pruning, and atomic flushes off the MainActor on a dedicated serial background I/O queue.
    public convenience init(
        fileURL: URL,
        notificationCenter: NotificationCenter = .default
    ) {
        self.init(
            fileURL: fileURL,
            scheduler: ComposerDraftStore.dispatchScheduler,
            notificationCenter: notificationCenter,
            backgroundIO: true
        )
    }

    public init(
        fileURL: URL,
        scheduler: @escaping Scheduler,
        notificationCenter: NotificationCenter = .default,
        backgroundIO: Bool = false
    ) {
        self.fileURL = fileURL
        self.scheduler = scheduler
        self.backgroundIO = backgroundIO
        self.ioQueue = DispatchQueue(label: "si.goat.composer-draft-store.io", qos: .utility)
        self.notificationCenter = notificationCenter
        if backgroundIO {
            ioQueue.async { [weak self] in
                self?.hydrateFromDiskOnIOQueue()
            }
        } else {
            hydrateSynchronously()
        }
    }

    private func hydrateSynchronously() {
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
        _hydrationFailed = failed
        isHydrated = true
    }

    private func hydrateFromDiskOnIOQueue() {
        var loadedDrafts: [String: ComposerDraftRecord] = [:]
        var readError: String?
        if FileManager.default.fileExists(atPath: fileURL.path) {
            do {
                let data = try Data(contentsOf: fileURL)
                let decoder = JSONDecoder()
                decoder.dateDecodingStrategy = .iso8601
                loadedDrafts = try decoder.decode(FileShape.self, from: data).drafts
            } catch {
                readError = "Composer drafts could not be read: \(error.localizedDescription)"
            }
        }
        let (hydratedKeys, shouldFlushNow) = lock.withLock { () -> ([String], Bool) in
            if let readError {
                _hydrationFailed = true
                _lastWriteError = readError
                isHydrated = true
                let flushNow = pendingFlushAfterHydration
                pendingFlushAfterHydration = false
                return ([], flushNow)
            }
            var mergedKeys: [String] = []
            for (key, record) in loadedDrafts where !touchedKeysBeforeHydration.contains(key) {
                drafts[key] = record
                mergedKeys.append(key)
            }
            touchedKeysBeforeHydration.removeAll()
            isHydrated = true
            let flushNow = pendingFlushAfterHydration
            pendingFlushAfterHydration = false
            return (mergedKeys, flushNow)
        }
        if readError != nil {
            postErrorChange()
        }
        for key in hydratedKeys {
            postDraftChange(for: key, hydrated: true)
        }
        if shouldFlushNow {
            performFlushOnIOQueue()
        }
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
    public static let draftHydratedUserInfoKey = "draftHydrated"

    private func postErrorChange() {
        notificationCenter.post(name: Self.errorDidChangeNotification, object: self)
    }

    func postDraftChange(for key: String, hydrated: Bool = false) {
        var userInfo: [AnyHashable: Any] = [Self.draftKeyUserInfoKey: key]
        if hydrated {
            userInfo[Self.draftHydratedUserInfoKey] = true
        }
        notificationCenter.post(
            name: Self.draftDidChangeNotification,
            object: self,
            userInfo: userInfo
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
        if backgroundIO {
            setDraftOffMainActor(text, attachments: attachments, for: key, now: now, pruneUnlisted: pruneUnlisted)
            return
        }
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

    private func setDraftOffMainActor(
        _ text: String,
        attachments: [ComposerAttachmentItem],
        for key: String,
        now: Date,
        pruneUnlisted: Bool
    ) {
        struct PendingCopy: Sendable {
            let item: ComposerAttachmentItem
        }
        let (shouldSchedule, copiesToRun, shouldPrune) = lock.withLock { () -> (Bool, [PendingCopy], Bool) in
            if !isHydrated {
                touchedKeysBeforeHydration.insert(key)
            }
            if text.isEmpty && attachments.isEmpty {
                let removed = drafts.removeValue(forKey: key) != nil
                guard removed || !isHydrated else { return (false, [], pruneUnlisted) }
                let schedule: Bool
                if !writeScheduled {
                    writeScheduled = true
                    schedule = true
                } else {
                    schedule = false
                }
                return (schedule, [], pruneUnlisted)
            }
            let previous = drafts[key]?.attachments ?? []
            _attachmentError = nil
            var pendingCopies: [PendingCopy] = []
            let durablePrefix = keyDirectory(key).standardizedFileURL.path + "/"
            let nextAttachments: [ComposerDraftRecord.Attachment] = attachments.map { item in
                if let prior = previous.first(where: { $0.id == item.id }),
                   let priorURL = URL(string: prior.localURI), priorURL.isFileURL,
                   priorURL.standardizedFileURL.path.hasPrefix(durablePrefix) {
                    return prior
                }
                if let prior = previous.first(where: { $0.id == item.id && $0.localURI == item.localURI }) {
                    return prior
                }
                if let source = URL(string: item.localURI), source.isFileURL {
                    let targetDir = keyDirectory(key).appendingPathComponent(safeComponent(item.id), isDirectory: true)
                    let target = targetDir.appendingPathComponent(source.lastPathComponent)
                    if source.standardizedFileURL != target.standardizedFileURL {
                        pendingCopies.append(PendingCopy(item: item))
                    }
                }
                return ComposerDraftRecord.Attachment(item)
            }
            drafts[key] = ComposerDraftRecord(
                text: text,
                attachments: nextAttachments,
                updatedAt: now
            )
            let schedule: Bool
            if !writeScheduled {
                writeScheduled = true
                schedule = true
            } else {
                schedule = false
            }
            return (schedule, pendingCopies, pruneUnlisted)
        }
        if !copiesToRun.isEmpty || shouldPrune {
            ioQueue.async { [weak self] in
                guard let self else { return }
                var updatedDurableURI = false
                var encounteredCopyError = false
                for copy in copiesToRun {
                    let item = copy.item
                    guard let source = URL(string: item.localURI), source.isFileURL,
                          FileManager.default.fileExists(atPath: source.path) else {
                        continue
                    }
                    let directory = self.keyDirectory(key).appendingPathComponent(self.safeComponent(item.id), isDirectory: true)
                    let target = directory.appendingPathComponent(source.lastPathComponent)
                    guard source.standardizedFileURL != target.standardizedFileURL else { continue }
                    do {
                        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                        if FileManager.default.fileExists(atPath: target.path) {
                            try FileManager.default.removeItem(at: target)
                        }
                        try FileManager.default.copyItem(at: source, to: target)
                        let didRebind = self.lock.withLock { () -> Bool in
                            guard let current = self.drafts[key],
                                  let idx = current.attachments.firstIndex(where: { $0.id == item.id && $0.localURI == item.localURI }) else {
                                return false
                            }
                            var updated = current.attachments
                            updated[idx] = ComposerDraftRecord.Attachment(item, localURI: target.absoluteString)
                            self.drafts[key] = ComposerDraftRecord(
                                text: current.text,
                                attachments: updated,
                                updatedAt: current.updatedAt
                            )
                            return true
                        }
                        if didRebind { updatedDurableURI = true }
                    } catch {
                        self.lock.withLock {
                            self._attachmentError = "A draft attachment could not be saved: \(error.localizedDescription)"
                        }
                        encounteredCopyError = true
                    }
                }
                if shouldPrune {
                    self.pruneAttachmentDirectoriesOffLock(key: key)
                }
                if updatedDurableURI {
                    let needsFlush = self.lock.withLock { () -> Bool in
                        guard !self.writeScheduled else { return false }
                        self.writeScheduled = true
                        return true
                    }
                    if needsFlush {
                        self.scheduler(Self.debounceSeconds) { [weak self] in self?.flush() }
                    }
                }
                if encounteredCopyError {
                    self.postErrorChange()
                }
            }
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
            if !isHydrated {
                touchedKeysBeforeHydration.insert(key)
            }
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
        let releasedToPrune: [String] = lock.withLock {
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
            guard !released.isEmpty else { return [] }
            if !backgroundIO {
                let draftIDs = Set((drafts[key]?.attachments ?? []).map(\.id))
                let directory = keyDirectory(key)
                for id in released where !draftIDs.contains(id) {
                    try? FileManager.default.removeItem(at: directory.appendingPathComponent(safeComponent(id)))
                }
                removeEmptyKeyDirectory(key)
                return []
            }
            return released
        }
        if !releasedToPrune.isEmpty {
            ioQueue.async { [weak self] in
                guard let self else { return }
                let toDelete = self.lock.withLock { () -> [String] in
                    let draftIDs = Set((self.drafts[key]?.attachments ?? []).map(\.id))
                    let pinnedIDs = Set((self.pinnedAttachmentIDs[key] ?? [:]).keys)
                    return releasedToPrune.filter { !draftIDs.contains($0) && !pinnedIDs.contains($0) }
                }
                let directory = self.keyDirectory(key)
                for id in toDelete {
                    try? FileManager.default.removeItem(at: directory.appendingPathComponent(self.safeComponent(id)))
                }
                self.removeEmptyKeyDirectory(key)
            }
        }
    }

    private func pruneAttachmentDirectoriesOffLock(key: String) {
        let directory = keyDirectory(key)
        guard let entries = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return }
        let keep: Set<String> = lock.withLock {
            let draftIDs = Set((drafts[key]?.attachments ?? []).map(\.id))
            let pinned = Set((pinnedAttachmentIDs[key] ?? [:]).keys)
            return Set(draftIDs.union(pinned).map(safeComponent))
        }
        for entry in entries where !keep.contains(entry) {
            try? FileManager.default.removeItem(at: directory.appendingPathComponent(entry))
        }
        removeEmptyKeyDirectory(key)
    }

    /// Flushes only when a debounced write is pending or a previous write failed (RN `use-composer-drafts.ts:1009-1025`).
    public func flushIfPending() {
        let shouldFlush = lock.withLock { writeScheduled || needsWriteRetry }
        guard shouldFlush else { return }
        flush()
    }

    /// Writes the current map now (debounce fire, app leaving the foreground, tests).
    /// When `backgroundIO` is enabled, disk I/O runs on the dedicated serial background I/O queue and never
    /// blocks the MainActor.
    public func flush() {
        if backgroundIO {
            if Thread.isMainThread {
                ioQueue.async { [weak self] in
                    self?.performFlushOnIOQueue()
                }
            } else {
                ioQueue.sync {
                    self.performFlushOnIOQueue()
                }
            }
            return
        }
        performFlushSynchronously()
    }

    private func performFlushSynchronously() {
        lock.withLock {
            writeScheduled = false
            guard !_hydrationFailed else {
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

    private func performFlushOnIOQueue() {
        enum Snapshot {
            case deferUntilHydrated
            case hydrationFailed
            case ready([String: ComposerDraftRecord])
        }
        let snapshot: Snapshot = lock.withLock {
            writeScheduled = false
            if !isHydrated {
                pendingFlushAfterHydration = true
                return .deferUntilHydrated
            }
            if _hydrationFailed {
                needsWriteRetry = false
                _lastWriteError = "Composer drafts were not saved because the existing drafts file could not be read."
                return .hydrationFailed
            }
            return .ready(drafts)
        }
        switch snapshot {
        case .deferUntilHydrated:
            return
        case .hydrationFailed:
            postErrorChange()
            return
        case .ready(let draftsToWrite):
            do {
                try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                let encoder = JSONEncoder()
                encoder.dateEncodingStrategy = .iso8601
                encoder.outputFormatting = [.sortedKeys]
                try encoder.encode(FileShape(version: Self.schemaVersion, drafts: draftsToWrite)).write(to: fileURL, options: .atomic)
                lock.withLock {
                    needsWriteRetry = false
                    _lastWriteError = nil
                }
            } catch {
                lock.withLock {
                    needsWriteRetry = true
                    _lastWriteError = "Composer drafts could not be saved: \(error.localizedDescription)"
                }
            }
            postErrorChange()
        }
    }
}
