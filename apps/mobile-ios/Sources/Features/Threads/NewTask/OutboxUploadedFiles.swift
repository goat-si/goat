import Foundation

/// The files of queued messages that already reached the computer. When the answer to a message is lost, the next attempt has to
/// name the same uploads: the host refuses a repeated request ID with other arguments, although the task may be running.
final class OutboxUploadedFiles: @unchecked Sendable {
    static let shared = OutboxUploadedFiles(fileURL: NewTaskQueuedFiles.live.root.deletingLastPathComponent().appendingPathComponent("outbox-uploads.json"))

    /// The host deletes an upload that no message used after 24 hours (PENDING_ATTACHMENT_MAX_AGE_MS). An hour is left for the send.
    static let lifetime: TimeInterval = 23 * 60 * 60

    private struct Saved: Codable {
        var wire: Data
        var at: Date
    }

    private let fileURL: URL
    private let now: @Sendable () -> Date
    private let lock = NSLock()
    private var saved: [String: Saved]

    init(fileURL: URL, now: @escaping @Sendable () -> Date = Date.init) {
        self.fileURL = fileURL
        self.now = now
        saved = (try? Data(contentsOf: fileURL)).flatMap { try? JSONDecoder().decode([String: Saved].self, from: $0) } ?? [:]
    }

    /// The attachment as it was sent before, for the file at this place in the message.
    func wire(entryID: String?, index: Int, file: ComposerAttachmentItem) -> [String: Any]? {
        guard let key = key(entryID, index, file) else { return nil }
        let data = lock.withLock { saved[key].flatMap { isFresh($0) ? $0.wire : nil } }
        return data.flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }
    }

    func record(_ wire: [String: Any], entryID: String?, index: Int, file: ComposerAttachmentItem) {
        guard let key = key(entryID, index, file), let data = try? JSONSerialization.data(withJSONObject: wire) else { return }
        lock.withLock {
            saved = saved.filter { isFresh($0.value) }
            saved[key] = Saved(wire: data, at: now())
            try? FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? JSONEncoder().encode(saved).write(to: fileURL, options: .atomic)
        }
    }

    private func isFresh(_ value: Saved) -> Bool { now().timeIntervalSince(value.at) < Self.lifetime }

    /// An app update moves the container, so only the end of the path is compared. It changes when the message gets another file.
    private func key(_ entryID: String?, _ index: Int, _ file: ComposerAttachmentItem) -> String? {
        guard let entryID, !entryID.isEmpty else { return nil }
        let path = LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: file.localURI).pathComponents.suffix(3).joined(separator: "/")
        return "\(entryID)|\(index)|\(path)"
    }
}
