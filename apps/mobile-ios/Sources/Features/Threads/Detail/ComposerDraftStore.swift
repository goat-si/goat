import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct ComposerDraftRecord: Codable, Sendable, Equatable {
    public struct Attachment: Codable, Sendable, Equatable {
        public let id, fileName, mimeType, sizeLabel, localURI: String
        init(_ item: ComposerAttachmentItem, localURI: String? = nil) {
            id = item.id; fileName = item.fileName; mimeType = item.mimeType
            sizeLabel = item.sizeLabel; self.localURI = localURI ?? item.localURI
        }
    }
    public let text: String
    public let attachments: [Attachment]
    public let updatedAt: Date
    /// The quoted message, as the shared core writes it. A draft of an earlier build has none.
    var quotedMessage: String?
    var quote: GoatQuotedMessage? { quotedMessage.flatMap(GoatQuotedMessage.init(json:)) }
    public var attachmentItems: [ComposerAttachmentItem] {
        attachments.map { ComposerAttachmentItem(id: $0.id, fileName: $0.fileName, mimeType: $0.mimeType, sizeLabel: $0.sizeLabel, localURI: $0.localURI) }
    }
}

/// File-backed composer draft store (`composer-drafts/drafts.json`, schema v1) with Rust
/// `composerRebaseIosAttachmentPath` container-UUID rebasing and unified sync/background I/O.
public final class ComposerDraftStore: @unchecked Sendable {
    public typealias Scheduler = @Sendable (_ delay: TimeInterval, _ work: @escaping @Sendable () -> Void) -> Void
    public static let debounceSeconds: TimeInterval = 0.2
    public static let schemaVersion = 1
    public static let errorDidChangeNotification = Notification.Name("ComposerDraftStoreErrorDidChange")
    public static let draftDidChangeNotification = Notification.Name("ComposerDraftStoreDraftDidChange")
    public static let draftKeyUserInfoKey = "draftKey"
    public static let draftHydratedUserInfoKey = "draftHydrated"
    public static let live = ComposerDraftStore(
        fileURL: (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory).appendingPathComponent("composer-drafts/drafts.json")
    )
    public static let dispatchScheduler: Scheduler = { delay, work in
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + delay, execute: work)
    }

    private struct FileShape: Codable { var version: Int; var drafts: [String: ComposerDraftRecord] }
    private let fileURL: URL
    private let scheduler: Scheduler
    private let backgroundIO: Bool
    private let ioQueue = DispatchQueue(label: "si.goat.composer-draft-store.io", qos: .utility)
    let notificationCenter: NotificationCenter
    private let lock = NSLock()
    private let writeLock = NSLock()
    private var drafts: [String: ComposerDraftRecord] = [:]
    private var writeScheduled = false, needsWriteRetry = false, pendingFlushAfterHydration = false, isHydrated = false, _hydrationFailed = false
    private var touchedKeysBeforeHydration: Set<String> = []
    private var writesPaused = false
    private var _lastWriteError, _attachmentError: String?
    private var pinnedAttachmentIDs: [String: [String: Int]] = [:]

    public var hydrationFailed: Bool { lock.withLock { _hydrationFailed } }
    public var lastWriteError: String? { lock.withLock { _lastWriteError ?? _attachmentError } }

    public convenience init(fileURL: URL, notificationCenter: NotificationCenter = .default) {
        self.init(fileURL: fileURL, scheduler: Self.dispatchScheduler, notificationCenter: notificationCenter, backgroundIO: true)
    }

    public init(fileURL: URL, scheduler: @escaping Scheduler, notificationCenter: NotificationCenter = .default, backgroundIO: Bool = false) {
        self.fileURL = fileURL; self.scheduler = scheduler; self.notificationCenter = notificationCenter; self.backgroundIO = backgroundIO
        if backgroundIO { ioQueue.async { [weak self] in self?.hydrateFromDisk(async: true) } } else { hydrateFromDisk(async: false) }
    }

    /// One key per thread, whether it is named by its plain ID or with its machine (`<machine>::<id>`).
    public static func key(environmentID: String?, threadID: String) -> String {
        guard let environmentID, !environmentID.isEmpty else { return "default::\(threadID)" }
        return "\(environmentID)::\(HostScopedThreadID.format(environmentID: environmentID, threadID: threadID))"
    }

    /// Moves drafts that earlier builds saved under the plain ID. Their files stay where they are. When both keys hold a
    /// draft, they become one, the newer text first. The other one can hold review comments its thread never showed.
    private static func canonicalized(_ stored: [String: ComposerDraftRecord]) -> [String: ComposerDraftRecord] {
        var drafts: [String: ComposerDraftRecord] = [:]
        for (name, record) in stored {
            var name = name
            if let parts = HostScopedThreadID.parse(name), parts.environmentID != "default" {
                name = key(environmentID: parts.environmentID, threadID: parts.threadID)
            }
            guard let other = drafts[name] else { drafts[name] = record; continue }
            let (newer, older) = !(other.updatedAt < record.updatedAt) ? (other, record) : (record, other)
            let texts = [newer.text] + (newer.text.contains(older.text) ? [] : [older.text])
            drafts[name] = ComposerDraftRecord(
                text: texts.filter { !$0.isEmpty }.joined(separator: "\n\n"),
                attachments: newer.attachments + older.attachments.filter { file in !newer.attachments.contains { $0.id == file.id } },
                updatedAt: newer.updatedAt, quotedMessage: newer.quotedMessage ?? older.quotedMessage
            )
        }
        return drafts
    }

    public struct ContainerRoots: Sendable, Equatable {
        public let documentsURI: String?
        public let cachesURI: String?
        public let temporaryURI: String?
        public let applicationSupportURI: String?

        public init(
            documentsURI: String? = nil,
            cachesURI: String? = nil,
            temporaryURI: String? = nil,
            applicationSupportURI: String? = nil
        ) {
            self.documentsURI = documentsURI
            self.cachesURI = cachesURI
            self.temporaryURI = temporaryURI
            self.applicationSupportURI = applicationSupportURI
        }

        public static func current(fileManager: FileManager = .default) -> ContainerRoots {
            ContainerRoots(
                documentsURI: fileManager.urls(for: .documentDirectory, in: .userDomainMask).first?.absoluteString,
                cachesURI: fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first?.absoluteString,
                temporaryURI: fileManager.temporaryDirectory.absoluteString,
                applicationSupportURI: fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?.absoluteString
            )
        }
    }

    /// Strict iOS container-UUID attachment rebaser backed by Rust `composer_rebase_ios_attachment_path`.
    public static func rebaseAttachmentPathOrThrow(_ attachmentURI: String, currentDocumentsURI: String) throws -> String {
        #if canImport(GoatClientCore)
        return try GoatClientCore.composerRebaseIosAttachmentPath(attachmentUri: attachmentURI, currentDocumentsUri: currentDocumentsURI)
        #else
        return try fallbackRebaseIosAttachmentPath(attachmentURI, currentDocumentsURI: currentDocumentsURI)
        #endif
    }

    public static func rebaseAttachmentPath(_ attachmentURI: String, currentDocumentsURI: String) -> String {
        if let docsRebased = try? rebaseAttachmentPathOrThrow(attachmentURI, currentDocumentsURI: currentDocumentsURI) {
            return docsRebased
        }
        let derived = Self.siblingContainerRoots(fromDocumentsURI: currentDocumentsURI)
        return rebaseStagedContainerAttachmentPath(attachmentURI, roots: derived) ?? attachmentURI
    }

    /// Rebases staged attachments across iOS app container relocations for `Documents`, `Library/Caches`,
    /// `tmp`, and `Library/Application Support` app-owned staging directories while rejecting path traversal
    /// and unowned directories.
    public static func rebaseAttachmentPath(_ attachmentURI: String, roots: ContainerRoots) -> String {
        if let docsURI = roots.documentsURI,
           let docsRebased = try? rebaseAttachmentPathOrThrow(attachmentURI, currentDocumentsURI: docsURI) {
            return docsRebased
        }
        return rebaseStagedContainerAttachmentPath(attachmentURI, roots: roots) ?? attachmentURI
    }

    public func rebaseDraftAttachments(for key: String, currentDocumentsURI: String, now: Date = Date()) -> ComposerDraftRecord? {
        let roots = Self.siblingContainerRoots(fromDocumentsURI: currentDocumentsURI)
        return rebaseDraftAttachments(for: key, roots: roots, now: now)
    }

    public func rebaseDraftAttachments(for key: String, roots: ContainerRoots, now: Date = Date()) -> ComposerDraftRecord? {
        let (record, shouldSchedule): (ComposerDraftRecord?, Bool) = lock.withLock {
            guard let existing = drafts[key] else { return (nil, false) }
            var changed = false
            let rebased = existing.attachments.map { att -> ComposerDraftRecord.Attachment in
                let uri = Self.rebaseAttachmentPath(att.localURI, roots: roots)
                if uri != att.localURI { changed = true }
                return ComposerDraftRecord.Attachment(
                    ComposerAttachmentItem(id: att.id, fileName: att.fileName, mimeType: att.mimeType, sizeLabel: att.sizeLabel, localURI: uri), localURI: uri
                )
            }
            guard changed else { return (existing, false) }
            let updated = ComposerDraftRecord(text: existing.text, attachments: rebased, updatedAt: now, quotedMessage: existing.quotedMessage)
            drafts[key] = updated
            return (updated, armWriteScheduleLocked())
        }
        if shouldSchedule { scheduler(Self.debounceSeconds) { [weak self] in self?.flush() } }
        return record
    }

    private func readDrafts() throws -> [String: ComposerDraftRecord] {
        guard FileManager.default.fileExists(atPath: fileURL.path) else { return [:] }
        let d = JSONDecoder(); d.dateDecodingStrategy = .iso8601
        let roots = Self.ContainerRoots.current()
        return try Self.canonicalized(d.decode(FileShape.self, from: Data(contentsOf: fileURL)).drafts).mapValues { rec in
            ComposerDraftRecord(text: rec.text, attachments: rec.attachments.map { att in
                let uri = Self.rebaseAttachmentPath(att.localURI, roots: roots)
                return ComposerDraftRecord.Attachment(ComposerAttachmentItem(id: att.id, fileName: att.fileName, mimeType: att.mimeType, sizeLabel: att.sizeLabel, localURI: uri), localURI: uri)
            }, updatedAt: rec.updatedAt, quotedMessage: rec.quotedMessage)
        }
    }

    /// Reads the file again after a failed first read, such as one made while the phone was locked. What was typed or
    /// cleared meanwhile wins over the file. Runs before every save; until it works nothing overwrites the file.
    private func retryFailedHydration() {
        guard lock.withLock({ _hydrationFailed }), let loaded = try? readDrafts() else { return }
        let restored = lock.withLock { () -> [String] in
            guard _hydrationFailed else { return [] }
            var merged: [String] = []
            for (k, rec) in loaded where !touchedKeysBeforeHydration.contains(k) { drafts[k] = rec; merged.append(k) }
            touchedKeysBeforeHydration.removeAll()
            _hydrationFailed = false; _lastWriteError = nil
            return merged
        }
        for key in restored { postDraftChange(for: key, hydrated: true) }
    }

    /// Tries the read again a few times without waiting for the next edit.
    private func scheduleHydrationRetry(attempt: Int = 0) {
        guard attempt < 6 else { return }
        scheduler(TimeInterval(1 << attempt)) { [weak self] in
            guard let self, self.hydrationFailed else { return }
            self.flush()
            if self.hydrationFailed { self.scheduleHydrationRetry(attempt: attempt + 1) }
        }
    }

    private func hydrateFromDisk(async: Bool) {
        var loaded: [String: ComposerDraftRecord] = [:]; var readError: String?
        do { loaded = try readDrafts() } catch { readError = GoatL10n.sourceText("Composer drafts could not be read: \(error.localizedDescription)") }
        let (hydratedKeys, shouldFlush) = lock.withLock { () -> ([String], Bool) in
            if let readError {
                _hydrationFailed = true; _lastWriteError = readError; isHydrated = true
                let flushNow = pendingFlushAfterHydration; pendingFlushAfterHydration = false; return ([], flushNow)
            }
            var merged: [String] = []
            for (k, rec) in loaded where !touchedKeysBeforeHydration.contains(k) { drafts[k] = rec; merged.append(k) }
            touchedKeysBeforeHydration.removeAll(); isHydrated = true
            let flushNow = pendingFlushAfterHydration; pendingFlushAfterHydration = false
            return (merged, flushNow)
        }
        if readError != nil { scheduleHydrationRetry() }
        if loaded.values.contains(where: { ComposerSecretScanner.redactedForStorage($0.text) != $0.text }), lock.withLock({ armWriteScheduleLocked() }) {
            scheduler(Self.debounceSeconds) { [weak self] in self?.flush() }
        }
        guard async else { return }
        if readError != nil { postErrorChange() }
        for key in hydratedKeys { postDraftChange(for: key, hydrated: true) }
        if shouldFlush { performFlush() }
    }

    private func postErrorChange() { notificationCenter.post(name: Self.errorDidChangeNotification, object: self) }

    func postDraftChange(for key: String, hydrated: Bool = false) {
        var info: [AnyHashable: Any] = [Self.draftKeyUserInfoKey: key]
        if hydrated { info[Self.draftHydratedUserInfoKey] = true }
        notificationCenter.post(name: Self.draftDidChangeNotification, object: self, userInfo: info)
    }

    public func draft(for key: String) -> ComposerDraftRecord? { lock.withLock { drafts[key] } }
    fileprivate func draftKeysAfterReading() -> [String] {
        if backgroundIO { ioQueue.sync { retryFailedHydration() } }
        return lock.withLock { Array(drafts.keys) }
    }
    /// Deletes the files of a removed machine's drafts. A draft of an earlier build kept them in the folder of its old key.
    fileprivate func removeAttachmentFolders(environmentID: String) {
        let remove: @Sendable () -> Void = { [weak self] in
            guard let self else { return }
            let folder = self.fileURL.deletingLastPathComponent().appendingPathComponent("attachments", isDirectory: true)
            for name in (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [] {
                guard let key = name.removingPercentEncoding, Self.draftKey(key, belongsTo: environmentID) else { continue }
                let keep = self.lock.withLock { Set((self.drafts[key]?.attachments ?? []).map(\.id)).union((self.pinnedAttachmentIDs[key] ?? [:]).keys) }
                self.pruneDirectory(key: key, keepingEncoded: Set(keep.map(self.safeComponent)))
            }
        }
        if backgroundIO { ioQueue.async(execute: remove) } else { remove() }
    }

    /// `quote` left out keeps the one the draft has.
    public func setDraft(
        _ text: String, attachments: [ComposerAttachmentItem], quote: GoatQuotedMessage?? = nil, for key: String, now: Date = Date(),
        pruneUnlisted: Bool = true
    ) {
        let text = ComposerSecretScanner.redactedForStorage(text), nextQuote = quote.map { $0?.redactedForStorage.json }
        let (shouldSchedule, pendingCopies, shouldPrune) = lock.withLock { () -> (Bool, [ComposerAttachmentItem], Bool) in
            let awaitsFile = !isHydrated || _hydrationFailed
            if awaitsFile { touchedKeysBeforeHydration.insert(key) }
            let quoted = nextQuote ?? drafts[key]?.quotedMessage
            if text.isEmpty && attachments.isEmpty && quoted == nil {
                let removed = drafts.removeValue(forKey: key) != nil
                if !backgroundIO && pruneUnlisted { pruneDirectory(key: key, keepingIDs: []) }
                guard removed || awaitsFile else { return (false, [], backgroundIO && pruneUnlisted) }
                return (armWriteScheduleLocked(), [], backgroundIO && pruneUnlisted)
            }
            let previous = drafts[key]?.attachments ?? []; _attachmentError = nil
            var copies: [ComposerAttachmentItem] = []
            let durablePrefix = keyDirectory(key).standardizedFileURL.path + "/"
            let nextAttachments = attachments.map { item -> ComposerDraftRecord.Attachment in
                if let prior = previous.first(where: { $0.id == item.id }), let pURL = URL(string: prior.localURI), pURL.isFileURL,
                   (backgroundIO ? pURL.standardizedFileURL.path.hasPrefix(durablePrefix) : FileManager.default.fileExists(atPath: pURL.path)) { return prior }
                if backgroundIO, let prior = previous.first(where: { $0.id == item.id && $0.localURI == item.localURI }) { return prior }
                if backgroundIO {
                    if let src = URL(string: item.localURI), src.isFileURL,
                       src.standardizedFileURL != attachmentTargetURL(for: item, key: key, source: src).standardizedFileURL { copies.append(item) }
                    return ComposerDraftRecord.Attachment(item)
                }
                return copyDurableAttachment(item, key: key) { _attachmentError = $0 }
            }
            drafts[key] = ComposerDraftRecord(text: text, attachments: nextAttachments, updatedAt: now, quotedMessage: quoted)
            if !backgroundIO && pruneUnlisted { pruneDirectory(key: key, keepingIDs: Set(attachments.map(\.id))) }
            return (armWriteScheduleLocked(), copies, backgroundIO && pruneUnlisted)
        }
        if backgroundIO && (!pendingCopies.isEmpty || shouldPrune) {
            ioQueue.async { [weak self] in
                guard let self else { return }
                var rebound = false, copyError = false
                for item in pendingCopies {
                    let saved = self.copyDurableAttachment(item, key: key) { err in self.lock.withLock { self._attachmentError = err }; copyError = true }
                    guard saved.localURI != item.localURI else { continue }
                    if self.lock.withLock({ () -> Bool in
                        guard let cur = self.drafts[key], let idx = cur.attachments.firstIndex(where: { $0.id == item.id && $0.localURI == item.localURI }) else { return false }
                        var updated = cur.attachments; updated[idx] = saved
                        self.drafts[key] = ComposerDraftRecord(text: cur.text, attachments: updated, updatedAt: cur.updatedAt, quotedMessage: cur.quotedMessage); return true
                    }) { rebound = true }
                }
                if shouldPrune {
                    let keep = self.lock.withLock { Set((self.drafts[key]?.attachments ?? []).map(\.id)).union((self.pinnedAttachmentIDs[key] ?? [:]).keys) }
                    self.pruneDirectory(key: key, keepingEncoded: Set(keep.map(self.safeComponent)))
                }
                if rebound && self.lock.withLock({ self.armWriteScheduleLocked() }) { self.scheduler(Self.debounceSeconds) { [weak self] in self?.flush() } }
                if copyError { self.postErrorChange() }
            }
        }
        if shouldSchedule { scheduler(Self.debounceSeconds) { [weak self] in self?.flush() } }
        postErrorChange()
    }

    func appendDurableTextAttachment(id: String, fileName: String, mimeType: String, data: Data, for key: String, now: Date) throws -> ComposerAttachmentItem {
        let (item, shouldSchedule) = try lock.withLock { () -> (ComposerAttachmentItem, Bool) in
            if !isHydrated || _hydrationFailed { touchedKeysBeforeHydration.insert(key) }
            let existing = drafts[key]; let existingAtts = existing?.attachments ?? []
            guard existingAtts.count < ComposerAttachmentMenuModel.maxAttachments else {
                throw ComposerTerminalOutputError.attachmentLimitReached(max: ComposerAttachmentMenuModel.maxAttachments)
            }
            let dir = keyDirectory(key).appendingPathComponent(safeComponent(id), isDirectory: true)
            let target = dir.appendingPathComponent(fileName)
            do { try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true); try data.write(to: target, options: .atomic) }
            catch { throw ComposerTerminalOutputError.writeFailed(error.localizedDescription) }
            let item = ComposerAttachmentItem(id: id, fileName: fileName, mimeType: mimeType, sizeLabel: StorageCacheBreakdown.formatBytes(Int64(data.count)), localURI: target.absoluteString)
            drafts[key] = ComposerDraftRecord(text: existing?.text ?? "", attachments: existingAtts + [ComposerDraftRecord.Attachment(item, localURI: target.absoluteString)], updatedAt: now, quotedMessage: existing?.quotedMessage)
            return (item, armWriteScheduleLocked())
        }
        if shouldSchedule { scheduler(Self.debounceSeconds) { [weak self] in self?.flush() } }
        postDraftChange(for: key); return item
    }

    public func pinAttachments(_ ids: [String], for key: String) {
        guard !ids.isEmpty else { return }
        lock.withLock { for id in ids { pinnedAttachmentIDs[key, default: [:]][id, default: 0] += 1 } }
    }

    public func unpinAttachments(_ ids: [String], for key: String) {
        guard !ids.isEmpty else { return }
        let released: [String] = lock.withLock {
            var out: [String] = []
            for id in ids {
                guard let c = pinnedAttachmentIDs[key]?[id] else { continue }
                if c > 1 { pinnedAttachmentIDs[key]?[id] = c - 1 } else { pinnedAttachmentIDs[key]?[id] = nil; out.append(id) }
            }
            if pinnedAttachmentIDs[key]?.isEmpty == true { pinnedAttachmentIDs[key] = nil }
            guard !out.isEmpty else { return [] }
            if !backgroundIO {
                let keep = Set((drafts[key]?.attachments ?? []).map(\.id))
                removeAttachmentEntries(out.filter { !keep.contains($0) }, for: key); return []
            }
            return out
        }
        guard !released.isEmpty else { return }
        ioQueue.async { [weak self] in
            guard let self else { return }
            let toDelete = self.lock.withLock {
                let keep = Set((self.drafts[key]?.attachments ?? []).map(\.id)).union((self.pinnedAttachmentIDs[key] ?? [:]).keys)
                return released.filter { !keep.contains($0) }
            }
            self.removeAttachmentEntries(toDelete, for: key)
        }
    }

    public func flushIfPending() { if lock.withLock({ writeScheduled || needsWriteRetry }) { flush() } }
    public func flush() {
        if backgroundIO { if Thread.isMainThread { ioQueue.async { [weak self] in self?.performFlush() } } else { ioQueue.sync { self.performFlush() } }; return }
        performFlush()
    }

    private func armWriteScheduleLocked() -> Bool { guard !writeScheduled else { return false }; writeScheduled = true; return true }

    private func performFlush() {
        enum Snap { case deferHydration, failed, ready([String: ComposerDraftRecord]) }
        writeLock.withLock {
            guard !lock.withLock({ if writesPaused { writeScheduled = false }; return writesPaused }) else { return }
            retryFailedHydration()
            let snap: Snap = lock.withLock {
                writeScheduled = false
                if backgroundIO && !isHydrated { pendingFlushAfterHydration = true; return .deferHydration }
                if _hydrationFailed {
                    needsWriteRetry = true
                    _lastWriteError = GoatL10n.sourceText("Composer drafts were not saved because the existing drafts file could not be read.")
                    return .failed
                }
                return .ready(drafts)
            }
            switch snap {
            case .deferHydration: return
            case .failed: postErrorChange()
            case .ready(let payload):
                do {
                    try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
                    let enc = JSONEncoder(); enc.dateEncodingStrategy = .iso8601; enc.outputFormatting = [.sortedKeys]
                    // The file never holds a key, not even one that an earlier build wrote.
                    let clean = payload.mapValues { ComposerDraftRecord(text: ComposerSecretScanner.redactedForStorage($0.text), attachments: $0.attachments, updatedAt: $0.updatedAt, quotedMessage: $0.quotedMessage) }
                    try enc.encode(FileShape(version: Self.schemaVersion, drafts: clean)).write(to: fileURL, options: .atomic)
                    lock.withLock { needsWriteRetry = false; _lastWriteError = nil }
                } catch {
                    let message = GoatL10n.sourceText("Composer drafts could not be saved: \(error.localizedDescription)")
                    lock.withLock { needsWriteRetry = true; _lastWriteError = message }
                }
                postErrorChange()
            }
        }
    }

    /// Writes what is waiting, and returns once it is on disk.
    func flushAndWait() {
        flushIfPending()
        if backgroundIO { ioQueue.sync {} }
    }

    /// Returns once no write runs. The file belongs to the caller until `reloadAndResumeWrites` (the end of Demo Mode).
    func pauseWrites() {
        writeLock.withLock { lock.withLock { writesPaused = true } }
        if backgroundIO { ioQueue.sync {} }
    }

    /// Forgets what is in memory and reads the file again.
    func reloadAndResumeWrites() {
        writeLock.withLock {
            lock.withLock {
                drafts = [:]; pinnedAttachmentIDs = [:]; touchedKeysBeforeHydration = []
                writeScheduled = false; needsWriteRetry = false; pendingFlushAfterHydration = false
                isHydrated = false; _hydrationFailed = false; _lastWriteError = nil; _attachmentError = nil
                writesPaused = false
            }
        }
        if backgroundIO { ioQueue.async { [weak self] in self?.hydrateFromDisk(async: true) } } else { hydrateFromDisk(async: false) }
    }

    private func safeComponent(_ v: String) -> String { v.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? String(v.hashValue) }
    private func keyDirectory(_ key: String) -> URL {
        fileURL.deletingLastPathComponent().appendingPathComponent("attachments", isDirectory: true).appendingPathComponent(safeComponent(key), isDirectory: true)
    }
    private func attachmentTargetURL(for item: ComposerAttachmentItem, key: String, source: URL) -> URL {
        keyDirectory(key).appendingPathComponent(safeComponent(item.id), isDirectory: true).appendingPathComponent(source.lastPathComponent)
    }

    private func copyDurableAttachment(_ item: ComposerAttachmentItem, key: String, onError: (String) -> Void) -> ComposerDraftRecord.Attachment {
        guard let src = URL(string: item.localURI), src.isFileURL, FileManager.default.fileExists(atPath: src.path) else { return ComposerDraftRecord.Attachment(item) }
        let target = attachmentTargetURL(for: item, key: key, source: src)
        guard src.standardizedFileURL != target.standardizedFileURL else { return ComposerDraftRecord.Attachment(item) }
        do {
            try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: target.path) { try FileManager.default.removeItem(at: target) }
            try FileManager.default.copyItem(at: src, to: target)
            return ComposerDraftRecord.Attachment(item, localURI: target.absoluteString)
        } catch {
            onError(GoatL10n.sourceText("A draft attachment could not be saved: \(error.localizedDescription)"))
            return ComposerDraftRecord.Attachment(item)
        }
    }

    private func pruneDirectory(key: String, keepingIDs ids: Set<String>) {
        pruneDirectory(key: key, keepingEncoded: Set(ids.union((pinnedAttachmentIDs[key] ?? [:]).keys).map(safeComponent)))
    }
    private func pruneDirectory(key: String, keepingEncoded keep: Set<String>) {
        let dir = keyDirectory(key)
        guard let entries = try? FileManager.default.contentsOfDirectory(atPath: dir.path) else { return }
        for e in entries where !keep.contains(e) { try? FileManager.default.removeItem(at: dir.appendingPathComponent(e)) }
        if let rem = try? FileManager.default.contentsOfDirectory(atPath: dir.path), rem.isEmpty { try? FileManager.default.removeItem(at: dir) }
    }
    private func removeAttachmentEntries(_ ids: [String], for key: String) {
        let dir = keyDirectory(key)
        for id in ids { try? FileManager.default.removeItem(at: dir.appendingPathComponent(safeComponent(id))) }
        if let rem = try? FileManager.default.contentsOfDirectory(atPath: dir.path), rem.isEmpty { try? FileManager.default.removeItem(at: dir) }
    }

    private static func siblingContainerRoots(fromDocumentsURI currentDocumentsURI: String) -> ContainerRoots {
        var trimmed = currentDocumentsURI.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.hasSuffix("/") { trimmed.removeLast() }
        let suffix = "/Documents"
        guard trimmed.lowercased().hasSuffix(suffix.lowercased()) else {
            return ContainerRoots(documentsURI: currentDocumentsURI)
        }
        let containerBase = String(trimmed.dropLast(suffix.count))
        let isFileURI = containerBase.lowercased().hasPrefix("file:")
        let appSupportSuffix = isFileURI ? "/Library/Application%20Support" : "/Library/Application Support"
        return ContainerRoots(
            documentsURI: trimmed,
            cachesURI: "\(containerBase)/Library/Caches",
            temporaryURI: "\(containerBase)/tmp",
            applicationSupportURI: "\(containerBase)\(appSupportSuffix)"
        )
    }

    private static func parseValidatedLocalPath(_ raw: String) -> (path: String, isFileURI: Bool)? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.contains("\\"),
              !trimmed.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }) else {
            return nil
        }
        if trimmed.lowercased().hasPrefix("file:") {
            guard trimmed.lowercased().hasPrefix("file:///"),
                  !trimmed.contains("?"),
                  !trimmed.contains("#"),
                  let url = URL(string: trimmed),
                  url.isFileURL else {
                return nil
            }
            for seg in String(trimmed.dropFirst("file://".count)).split(separator: "/") {
                guard let decoded = String(seg).removingPercentEncoding else { return nil }
                guard seg != ".", seg != "..", decoded != ".", decoded != "..",
                      !decoded.contains("/"), !decoded.contains("\\"),
                      !decoded.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }) else {
                    return nil
                }
            }
            let normalized = url.path.hasPrefix("/private/var/") ? "/var/" + url.path.dropFirst("/private/var/".count) : url.path
            return (normalized, true)
        }
        guard !trimmed.hasPrefix("//"),
              !trimmed.contains(":"),
              !trimmed.split(separator: "/").contains(where: { $0 == "." || $0 == ".." }) else {
            return nil
        }
        let normalized = trimmed.hasPrefix("/private/var/") ? "/var/" + trimmed.dropFirst("/private/var/".count) : trimmed
        return (normalized, false)
    }

    private static func splitIOSContainerPath(_ path: String) -> (prefix: String, uuid: String, rest: String)? {
        let lower = path.lowercased()
        let marker = "/containers/data/application/"
        guard let markerRange = lower.range(of: marker) else { return nil }
        let afterMarker = path[markerRange.upperBound...]
        guard let slashIdx = afterMarker.firstIndex(of: "/") else { return nil }
        let uuidPart = String(afterMarker[..<slashIdx])
        guard UUID(uuidString: uuidPart) != nil else { return nil }
        let rest = String(afterMarker[afterMarker.index(after: slashIdx)...])
        guard !rest.isEmpty else { return nil }
        return (String(lower[..<markerRange.upperBound]), uuidPart, rest)
    }

    private static func isAllowedStagedSubpath(_ subpath: String, allowedRoots: [(prefix: String, singleFileOnly: Bool)]) -> Bool {
        let segments = subpath.split(separator: "/").map(String.init)
        guard !segments.isEmpty, !segments.contains("."), !segments.contains("..") else { return false }
        for rule in allowedRoots {
            let prefixSegments = rule.prefix.split(separator: "/").map(String.init)
            guard segments.count > prefixSegments.count,
                  Array(segments.prefix(prefixSegments.count)) == prefixSegments else { continue }
            let remainder = Array(segments.dropFirst(prefixSegments.count))
            if rule.singleFileOnly {
                guard remainder.count == 1, !remainder[0].isEmpty else { return false }
            }
            return true
        }
        return false
    }

    private static func rebaseStagedContainerAttachmentPath(_ attachmentURI: String, roots: ContainerRoots) -> String? {
        guard let parsedSrc = parseValidatedLocalPath(attachmentURI),
              let srcContainer = splitIOSContainerPath(parsedSrc.path) else {
            return nil
        }
        struct RootRule {
            let containerSubpath: String
            let targetRootURI: String?
            let allowedSubpaths: [(prefix: String, singleFileOnly: Bool)]
        }
        let rules: [RootRule] = [
            RootRule(
                containerSubpath: "Library/Caches/",
                targetRootURI: roots.cachesURI,
                allowedSubpaths: [("t3-composer-attachments", true)]
            ),
            RootRule(
                containerSubpath: "tmp/",
                targetRootURI: roots.temporaryURI,
                allowedSubpaths: [
                    ("t3-composer-attachments", true),
                    ("goat-review-attachments", true),
                    ("goat-composer-picks", false),
                    ("goat-newtask-picks", false),
                ]
            ),
            RootRule(
                containerSubpath: "Library/Application Support/",
                targetRootURI: roots.applicationSupportURI,
                allowedSubpaths: [("composer-drafts/attachments", false)]
            ),
        ]
        for rule in rules {
            guard let targetRootURI = rule.targetRootURI?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !targetRootURI.isEmpty,
                  srcContainer.rest.lowercased().hasPrefix(rule.containerSubpath.lowercased()) else {
                continue
            }
            let relativeSubpath = String(srcContainer.rest.dropFirst(rule.containerSubpath.count))
            guard isAllowedStagedSubpath(relativeSubpath, allowedRoots: rule.allowedSubpaths),
                  let parsedDst = parseValidatedLocalPath(targetRootURI) else {
                return nil
            }
            var dstPath = parsedDst.path
            while dstPath.count > 1 && dstPath.hasSuffix("/") { dstPath.removeLast() }
            let expectedDstRest = rule.containerSubpath.hasSuffix("/")
                ? String(rule.containerSubpath.dropLast())
                : rule.containerSubpath
            guard let dstContainer = splitIOSContainerPath(dstPath),
                  dstContainer.prefix == srcContainer.prefix,
                  dstContainer.rest.lowercased() == expectedDstRest.lowercased() else {
                return nil
            }
            var base = targetRootURI
            while base.hasSuffix("/") { base.removeLast() }
            if base.lowercased().hasPrefix("file:") {
                let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))
                let encoded = relativeSubpath
                    .split(separator: "/")
                    .map { String($0).addingPercentEncoding(withAllowedCharacters: allowed) ?? String($0) }
                    .joined(separator: "/")
                return "\(base)/\(encoded)"
            }
            return "\(base)/\(relativeSubpath)"
        }
        return nil
    }

    #if !canImport(GoatClientCore)
    private static func fallbackRebaseIosAttachmentPath(_ attachmentURI: String, currentDocumentsURI: String) throws -> String {
        func pathOf(_ raw: String) throws -> String {
            let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !t.isEmpty, !t.contains("\\"), !t.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }) else {
                throw GoatCoreError.rpcFailure(message: "Invalid attachment path.")
            }
            let p: String
            if t.lowercased().hasPrefix("file:") {
                guard t.lowercased().hasPrefix("file:///"), !t.contains("?"), !t.contains("#"), let u = URL(string: t), u.isFileURL else {
                    throw GoatCoreError.rpcFailure(message: "Invalid file URI.")
                }
                for seg in String(t.dropFirst("file://".count)).split(separator: "/") {
                    let dec = String(seg).removingPercentEncoding ?? String(seg)
                    guard seg != ".", seg != "..", dec != ".", dec != "..", !dec.contains("/"), !dec.contains("\\") else {
                        throw GoatCoreError.rpcFailure(message: "Attachment path traversal rejected.")
                    }
                }
                p = u.path
            } else {
                guard !t.hasPrefix("//"), !t.contains(":"), !t.split(separator: "/").contains(where: { $0 == "." || $0 == ".." }) else {
                    throw GoatCoreError.rpcFailure(message: "Invalid attachment path.")
                }
                p = t
            }
            return p.hasPrefix("/private/var/") ? "/var/" + p.dropFirst("/private/var/".count) : p
        }
        func prefix(_ doc: String) -> String? {
            let l = doc.lowercased(), m = "/containers/data/application/"
            guard let r = l.range(of: m), l.hasSuffix("/documents"),
                  UUID(uuidString: String(l[r.upperBound..<l.index(l.endIndex, offsetBy: -10)])) != nil else { return nil }
            return String(l[..<r.upperBound])
        }
        let src = try pathOf(attachmentURI), dst = "/" + (try pathOf(currentDocumentsURI)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let r = src.range(of: "/t3-composer-attachments/", options: .backwards) else {
            throw GoatCoreError.rpcFailure(message: "Attachment is not inside t3-composer-attachments.")
        }
        let srcDoc = String(src[..<r.lowerBound]), name = String(src[r.upperBound...])
        guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else { throw GoatCoreError.rpcFailure(message: "Invalid attachment filename.") }
        if srcDoc != dst {
            let hasUUID = name.count > 37 && name[name.index(name.startIndex, offsetBy: 36)] == "-" && UUID(uuidString: String(name.prefix(36))) != nil
            guard let sp = prefix(srcDoc), sp == prefix(dst), hasUUID else { throw GoatCoreError.rpcFailure(message: "Attachment container mismatch.") }
        }
        var base = currentDocumentsURI.trimmingCharacters(in: .whitespacesAndNewlines)
        while base.hasSuffix("/") { base.removeLast() }
        if base.lowercased().hasPrefix("file:") {
            let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))
            let encoded = name.addingPercentEncoding(withAllowedCharacters: allowed) ?? name
            return "\(base)/t3-composer-attachments/\(encoded)"
        }
        return "\(base)/t3-composer-attachments/\(name)"
    }
    #endif
}

// MARK: - Removed machines

extension ComposerDraftStore {
    /// True when a draft key names this machine: "<machine>::<thread>", and "default::<machine>::<thread>" from a composer
    /// that knew the machine only through its thread id.
    static func draftKey(_ key: String, belongsTo environmentID: String) -> Bool {
        guard !environmentID.isEmpty else { return false }
        return key.hasPrefix("\(environmentID)::") || key.hasPrefix("default::\(environmentID)::")
    }

    /// Deletes every draft of a removed machine with its attachments. Waits for the first read of the file, so that no
    /// draft can come back from it.
    public func removeDrafts(environmentID: String) {
        let keys = draftKeysAfterReading().filter { Self.draftKey($0, belongsTo: environmentID) }
        defer { removeAttachmentFolders(environmentID: environmentID) }
        guard !keys.isEmpty else { return }
        for key in keys {
            setDraft("", attachments: [], quote: .some(nil), for: key)
            postDraftChange(for: key)
        }
        flush()
    }
}
