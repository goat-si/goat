import Foundation
import os

/// Messages whose files are being uploaded. The composer is cleared when a send starts and the outbox entry is written after
/// the upload, so without this a message would be nowhere on disk if the app is stopped in between. Each entry holds the
/// message and copies of its files. An entry an earlier run left behind goes to the outbox, which uploads and sends it.
final class UploadingSendJournal: @unchecked Sendable {
    struct Entry: Codable, Sendable, Equatable {
        let entryID, clientRequestID, environmentID, scopeID, payloadJSON: String
        let attachmentPaths: [String]
    }

    /// The journal of this run of the app.
    static let current = OSAllocatedUnfairLock(initialState: UploadingSendJournal(directory: defaultDirectory))
    static var shared: UploadingSendJournal { current.withLock { $0 } }

    /// Next to the saved drafts: files below `composer-drafts/attachments` are found again after an app update moved the
    /// container (`ComposerDraftStore.rebaseAttachmentPath`). Tests get their own folder.
    private static var defaultDirectory: URL {
        let files = FileManager.default
        if NSClassFromString("XCTestCase") != nil {
            return files.temporaryDirectory.appendingPathComponent("composer-drafts-\(ProcessInfo.processInfo.processIdentifier)", isDirectory: true)
        }
        return (files.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? files.temporaryDirectory)
            .appendingPathComponent("composer-drafts", isDirectory: true)
    }

    private static let folderPrefix = "uploading-"
    private static let unusedFilesLifetime: TimeInterval = 7 * 24 * 60 * 60

    private let entriesURL: URL
    private let filesURL: URL
    private let lock = NSLock()
    /// Entries of earlier runs. Read before this run writes its own, so a send in progress is never among them.
    private var leftBehind: [URL]
    private var hasSwept = false

    init(directory: URL) {
        entriesURL = directory.appendingPathComponent("uploading", isDirectory: true)
        filesURL = directory.appendingPathComponent("attachments", isDirectory: true)
        leftBehind = ((try? FileManager.default.contentsOfDirectory(at: entriesURL, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.pathExtension == "json" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
    }

    private func entryURL(_ entryID: String) -> URL { entriesURL.appendingPathComponent("\(entryID).json") }
    private func folderURL(_ entryID: String) -> URL { filesURL.appendingPathComponent(Self.folderPrefix + entryID, isDirectory: true) }

    /// Returns once the message and its files are on disk. `payload` gets the copies as its attachments.
    func begin(
        entryID: String, clientRequestID: String, environmentID: String, scopeID: String,
        payload: [String: Any], attachments: [ComposerAttachmentItem]
    ) throws {
        do {
            let copies = try attachments.enumerated().map { index, item -> ComposerAttachmentItem in
                let source = LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: item.localURI)
                let folder = folderURL(entryID).appendingPathComponent(String(index), isDirectory: true)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                let copy = folder.appendingPathComponent(source.lastPathComponent)
                try FileManager.default.copyItem(at: source, to: copy)
                return ComposerAttachmentItem(
                    id: item.id, fileName: item.fileName, mimeType: item.mimeType, sizeLabel: item.sizeLabel, localURI: copy.absoluteString
                )
            }
            var payload = payload
            payload["attachments"] = LiveGoatCoreClient.encodeLocalOutboxAttachments(copies)
            let entry = Entry(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID,
                payloadJSON: LiveGoatCoreClientProjections.encodeJSON(payload), attachmentPaths: copies.map(\.localURI)
            )
            try FileManager.default.createDirectory(at: entriesURL, withIntermediateDirectories: true)
            try JSONEncoder().encode(entry).write(to: entryURL(entryID), options: .atomic)
        } catch {
            finish(entryID)
            throw error
        }
    }

    /// The outbox has the message, or the send failed and the composer has it again.
    func finish(_ entryID: String) {
        try? FileManager.default.removeItem(at: entryURL(entryID))
        try? FileManager.default.removeItem(at: folderURL(entryID))
    }

    /// Forgets every message for a machine that was removed, so that none is sent once it is paired again. A send still in
    /// progress reads the picked files, never these copies.
    func discard(environmentID: String) {
        lock.withLock {
            let saved = (try? FileManager.default.contentsOfDirectory(at: entriesURL, includingPropertiesForKeys: nil)) ?? []
            for url in saved where url.pathExtension == "json" {
                guard let data = try? Data(contentsOf: url), let entry = try? JSONDecoder().decode(Entry.self, from: data),
                      entry.environmentID == environmentID else { continue }
                finish(entry.entryID)
            }
            leftBehind.removeAll { !FileManager.default.fileExists(atPath: $0.path) }
        }
    }

    /// Hands every entry of an earlier run to `takeOver`. One it takes keeps its files, which the outbox entry reads from
    /// then on. Any other is offered again the next time.
    func recover(_ takeOver: (Entry) -> Bool) {
        lock.withLock {
            leftBehind.removeAll { url in
                guard let data = try? Data(contentsOf: url) else { return !FileManager.default.fileExists(atPath: url.path) }
                guard let entry = try? JSONDecoder().decode(Entry.self, from: data) else {
                    GoatCoreLog.warning("Dropped an unreadable entry of the upload journal")
                    try? FileManager.default.removeItem(at: url)
                    return true
                }
                guard takeOver(entry) else { return false }
                try? FileManager.default.removeItem(at: url)
                return true
            }
        }
    }

    /// Once per run, deletes copies older than a week that no waiting message names. `queuedPayloads` is nil when the outbox
    /// could not be read, and then nothing is deleted.
    func sweep(now: Date = Date(), queuedPayloads: () -> [String]?) {
        lock.withLock {
            guard !hasSwept, let queued = queuedPayloads() else { return }
            hasSwept = true
            let folders = (try? FileManager.default.contentsOfDirectory(at: filesURL, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
            for folder in folders where folder.lastPathComponent.hasPrefix(Self.folderPrefix) {
                let name = folder.lastPathComponent, entryID = String(name.dropFirst(Self.folderPrefix.count))
                guard let changed = (try? folder.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate,
                      now.timeIntervalSince(changed) > Self.unusedFilesLifetime,
                      !FileManager.default.fileExists(atPath: entryURL(entryID).path),
                      !queued.contains(where: { $0.contains(name) }) else { continue }
                try? FileManager.default.removeItem(at: folder)
            }
        }
    }
}

extension LiveGoatCoreClient {
    /// Puts messages whose upload was cut off when the app stopped into the outbox, under the request ID they had. The host
    /// takes a request ID once, so a message that did get out is not sent twice.
    func recoverInterruptedUploads() {
        guard !hasPendingHydrationRetry else { return }
        let journal = UploadingSendJournal.shared
        var recovered: [UploadingSendJournal.Entry] = []
        journal.recover { entry in
            guard lock.withLock({ pairedMachines[entry.environmentID] != nil }) else { return false }
            do {
                _ = try bridge.enqueueOutbox(
                    entryID: entry.entryID, clientRequestID: entry.clientRequestID, environmentID: entry.environmentID,
                    scopeID: entry.scopeID, kind: .threadMessage, payloadJSON: entry.payloadJSON, attachmentPaths: entry.attachmentPaths
                )
            } catch {
                GoatCoreLog.warning("A message cut off during its upload could not be queued: \(error)")
                return false
            }
            Self.recordLocalOutboxAttachmentPaths(entry.attachmentPaths, for: entry.entryID)
            recovered.append(entry)
            return true
        }
        journal.sweep {
            let machines = lock.withLock { machineOrder }
            return try? machines.flatMap { try bridge.listOutbox(environmentID: $0, scopeID: "").map(\.payloadJSON) }
        }
        for entry in recovered {
            invalidateOutboxEmptyCache(for: entry.environmentID)
            notifyPendingOutboxChanged(environmentID: entry.environmentID, threadID: entry.scopeID, isNewThreadCreation: false)
        }
        for environmentID in Set(recovered.map(\.environmentID)) {
            Task.detached(priority: .userInitiated) { [weak self] in await self?.drainPendingOutbox(environmentID: environmentID) }
        }
    }
}
