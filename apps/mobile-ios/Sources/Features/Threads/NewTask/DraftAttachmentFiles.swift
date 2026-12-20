import Foundation

struct DraftAttachmentFiles {
    let attachmentsRoot: URL

    func safeComponent(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? String(value.hashValue)
    }

    func keyDirectory(_ key: String) -> URL {
        attachmentsRoot.appendingPathComponent(safeComponent(key), isDirectory: true)
    }

    /// Staged files live in a purgeable cache, so a saved draft keeps its own copy next to drafts.json.
    /// Caller holds the lock.
    func durableAttachment(
        _ item: ComposerAttachmentItem,
        key: String,
        previous: [ComposerDraftRecord.Attachment],
        onError: (String) -> Void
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
            onError("A draft attachment could not be saved: \(error.localizedDescription)")
            return ComposerDraftRecord.Attachment(item)
        }
    }

    /// Caller holds the lock.
    func pruneAttachmentDirectories(key: String, keeping ids: Set<String>) {
        let directory = keyDirectory(key)
        guard let entries = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return }
        let keep = Set(ids.map(safeComponent))
        for entry in entries where !keep.contains(entry) {
            try? FileManager.default.removeItem(at: directory.appendingPathComponent(entry))
        }
    }

    func removeAttachmentFolder(key: String) {
        try? FileManager.default.removeItem(at: keyDirectory(key))
    }
}
