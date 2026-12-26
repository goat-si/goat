import Foundation
import UniformTypeIdentifiers

/// Canonical video/media MIME and extension detection matching RN (`@goat2/client/video-mime`).
/// Apple's `UTType(filenameExtension:)` returns nil for `.webm` / `.mkv` / `.ogv` on iOS/macOS,
/// so explicit extension normalization keeps staging, draft persistence, composer strip previews,
/// and sent-attachment playback consistent across `mp4`, `mov`, `webm`, and `m4v`.
public enum DraftAttachmentMediaMIME {
    public static let videoMimeByExtension: [String: String] = [
        "mp4": "video/mp4",
        "mov": "video/quicktime",
        "webm": "video/webm",
        "m4v": "video/x-m4v",
        "ogv": "video/ogg",
        "avi": "video/x-msvideo",
        "mkv": "video/x-matroska",
        "3gp": "video/3gpp",
        "3g2": "video/3gpp2",
    ]

    public static func normalizedBaseMimeType(_ raw: String) -> String {
        raw.split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
            .first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
    }

    public static func lowercaseFileExtension(from raw: String) -> String? {
        let stripped = raw
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? raw
        let trimmed = stripped.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let ext = URL(fileURLWithPath: trimmed).pathExtension.lowercased()
        return ext.isEmpty ? nil : ext
    }

    public static func videoMimeType(forExtension ext: String) -> String? {
        videoMimeByExtension[ext.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()]
    }

    public static func isVideo(mimeType: String, fileName: String, localURI: String = "") -> Bool {
        let baseMime = normalizedBaseMimeType(mimeType)
        if baseMime.hasPrefix("video/") { return true }
        if let ext = lowercaseFileExtension(from: fileName), videoMimeByExtension[ext] != nil {
            return true
        }
        if let ext = lowercaseFileExtension(from: localURI), videoMimeByExtension[ext] != nil {
            return true
        }
        return false
    }

    /// Resolves generic/empty MIME types (`""`, `"application/octet-stream"`) to canonical video or UTType MIME.
    public static func resolvedMimeType(
        rawMimeType: String,
        fileName: String,
        localURI: String = ""
    ) -> String {
        let baseMime = normalizedBaseMimeType(rawMimeType)
        if !baseMime.isEmpty && baseMime != "application/octet-stream" {
            return baseMime
        }
        let ext = lowercaseFileExtension(from: fileName) ?? lowercaseFileExtension(from: localURI)
        if let ext {
            if let videoMime = videoMimeByExtension[ext] {
                return videoMime
            }
            if let utMime = UTType(filenameExtension: ext)?.preferredMIMEType {
                return utMime
            }
        }
        return baseMime.isEmpty ? "application/octet-stream" : baseMime
    }

    /// Returns `true` only for pure video `PhotosPickerItem` content types, excluding Live Photos
    /// (which expose companion movie types alongside `.image` / `.livePhoto`).
    public static func isPickedVideoContentTypes(_ types: [UTType]) -> Bool {
        guard !types.isEmpty else { return false }
        if types.contains(where: { $0.conforms(to: .image) || $0.conforms(to: .livePhoto) }) {
            return false
        }
        return types.contains(where: {
            $0.conforms(to: .movie)
                || $0.conforms(to: .video)
                || $0.conforms(to: .audiovisualContent)
                || $0.identifier.lowercased().contains("webm")
        })
    }

    /// Returns a safe file extension for picked media temp copies (never falling back to `.jpg` for a video).
    public static func preferredFileExtension(
        forMimeType mimeType: String?,
        isVideoHint: Bool,
        existingExtension: String = ""
    ) -> String {
        let cleanExisting = existingExtension.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !cleanExisting.isEmpty {
            return cleanExisting
        }
        if let mimeType {
            let base = normalizedBaseMimeType(mimeType)
            switch base {
            case "video/mp4": return "mp4"
            case "video/quicktime": return "mov"
            case "video/webm": return "webm"
            case "video/x-m4v", "video/m4v": return "m4v"
            case "video/ogg": return "ogv"
            case "image/png": return "png"
            case "image/webp": return "webp"
            case "image/gif": return "gif"
            case "image/heic": return "heic"
            case "image/heif": return "heif"
            case "image/jpeg", "image/jpg": return "jpg"
            default:
                if let ext = UTType(mimeType: base)?.preferredFilenameExtension, !ext.isEmpty {
                    return ext
                }
            }
        }
        return isVideoHint ? "mp4" : "jpg"
    }
}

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
        onError: (GoatL10nSourceText) -> Void
    ) -> ComposerDraftRecord.Attachment {
        let normalizedMime = DraftAttachmentMediaMIME.resolvedMimeType(
            rawMimeType: item.mimeType,
            fileName: item.fileName,
            localURI: item.localURI
        )
        let normalizedItem = normalizedMime == item.mimeType
            ? item
            : ComposerAttachmentItem(
                id: item.id,
                fileName: item.fileName,
                mimeType: normalizedMime,
                sizeLabel: item.sizeLabel,
                localURI: item.localURI
            )
        if let prior = previous.first(where: { $0.id == normalizedItem.id }),
           let priorURL = URL(string: prior.localURI), priorURL.isFileURL,
           FileManager.default.fileExists(atPath: priorURL.path) {
            if prior.mimeType == normalizedMime {
                return prior
            }
            return ComposerDraftRecord.Attachment(normalizedItem, localURI: prior.localURI)
        }
        guard let source = URL(string: normalizedItem.localURI), source.isFileURL,
              FileManager.default.fileExists(atPath: source.path) else {
            return ComposerDraftRecord.Attachment(normalizedItem)
        }
        let directory = keyDirectory(key).appendingPathComponent(safeComponent(normalizedItem.id), isDirectory: true)
        let target = directory.appendingPathComponent(source.lastPathComponent)
        guard source.standardizedFileURL != target.standardizedFileURL else { return ComposerDraftRecord.Attachment(normalizedItem) }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: target.path) {
                try FileManager.default.removeItem(at: target)
            }
            try FileManager.default.copyItem(at: source, to: target)
            return ComposerDraftRecord.Attachment(normalizedItem, localURI: target.absoluteString)
        } catch {
            onError("A draft attachment could not be saved: \(error.localizedDescription)")
            return ComposerDraftRecord.Attachment(normalizedItem)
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
