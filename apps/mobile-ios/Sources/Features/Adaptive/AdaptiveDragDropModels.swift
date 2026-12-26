// iPad Split-View cross-pane drag-and-drop attachment handoff models, MIME/size/signature
// safety checks, filename sanitization, and composer slot normalization (PAR-15).

import Foundation

public enum AdaptiveDropKind: String, Equatable, Hashable, Sendable, Codable {
    case file
    case image
    case text
}

public struct AdaptiveDropPolicy: Equatable, Sendable {
    public static let `default` = AdaptiveDropPolicy()

    public var maxItemsPerDrop: Int
    public var maxTotalAttachments: Int
    public var maxFileBytes: Int64
    public var maxImageBytes: Int64
    public var maxTextUTF8Bytes: Int

    public init(
        maxItemsPerDrop: Int = 10,
        maxTotalAttachments: Int = ComposerAttachmentMenuModel.maxAttachments,
        maxFileBytes: Int64 = 25 * 1024 * 1024,
        maxImageBytes: Int64 = 20 * 1024 * 1024,
        maxTextUTF8Bytes: Int = 64 * 1024
    ) {
        self.maxItemsPerDrop = max(1, maxItemsPerDrop)
        self.maxTotalAttachments = max(1, maxTotalAttachments)
        self.maxFileBytes = max(1, maxFileBytes)
        self.maxImageBytes = max(1, maxImageBytes)
        self.maxTextUTF8Bytes = max(1, maxTextUTF8Bytes)
    }
}

public enum AdaptiveRawDropPayload: Equatable, Sendable {
    case text(String)
    case image(data: Data, suggestedFileName: String?, mimeType: String?)
    case file(
        url: URL,
        fileName: String?,
        mimeType: String?,
        byteSize: Int64?,
        isRegularFile: Bool,
        isSymbolicLink: Bool
    )
    case fileData(data: Data, fileName: String, mimeType: String?)
}

public struct AdaptiveNormalizedDropAttachment: Identifiable, Equatable, Hashable, Sendable {
    public var id: String
    public var kind: AdaptiveDropKind
    public var fileName: String
    public var mimeType: String
    public var byteCount: Int64
    public var sourceURL: URL?
    public var inlineData: Data?

    public init(
        id: String,
        kind: AdaptiveDropKind,
        fileName: String,
        mimeType: String,
        byteCount: Int64,
        sourceURL: URL? = nil,
        inlineData: Data? = nil
    ) {
        self.id = id
        self.kind = kind
        self.fileName = fileName
        self.mimeType = mimeType
        self.byteCount = byteCount
        self.sourceURL = sourceURL
        self.inlineData = inlineData
    }
}

public enum AdaptiveDropRejectionReason: Equatable, Hashable, Sendable {
    case emptyPayload
    case exceedsAttachmentSlotLimit(remaining: Int)
    case exceedsByteLimit(actual: Int64, max: Int64)
    case unsupportedMIMEType(String)
    case blockedFileExtension(String)
    case nonFileURL
    case notRegularFile
    case symlinkNotAllowed
    case invalidImageSignature
    case invalidFileName
}

public struct AdaptiveDropRejection: Equatable, Hashable, Sendable {
    public var itemIndex: Int
    public var fileName: String?
    public var reason: AdaptiveDropRejectionReason

    public init(itemIndex: Int, fileName: String?, reason: AdaptiveDropRejectionReason) {
        self.itemIndex = itemIndex
        self.fileName = fileName
        self.reason = reason
    }
}

public struct AdaptiveDropBatchResult: Equatable, Sendable {
    public var accepted: [AdaptiveNormalizedDropAttachment]
    public var insertedTextFragments: [String]
    public var rejected: [AdaptiveDropRejection]
    public var wasTruncatedBySlotLimit: Bool

    public init(
        accepted: [AdaptiveNormalizedDropAttachment],
        insertedTextFragments: [String],
        rejected: [AdaptiveDropRejection],
        wasTruncatedBySlotLimit: Bool
    ) {
        self.accepted = accepted
        self.insertedTextFragments = insertedTextFragments
        self.rejected = rejected
        self.wasTruncatedBySlotLimit = wasTruncatedBySlotLimit
    }

    public var hasAcceptedContent: Bool {
        !accepted.isEmpty || !insertedTextFragments.isEmpty
    }

    public var summaryMessage: String? {
        if !rejected.isEmpty, let first = rejected.first {
            switch first.reason {
            case .exceedsAttachmentSlotLimit:
                return GoatL10n.sourceText("Attachment limit reached.")
            case .exceedsByteLimit:
                return GoatL10n.sourceText("One or more dropped items exceed the maximum size limit.")
            case .blockedFileExtension, .unsupportedMIMEType, .invalidImageSignature:
                return GoatL10n.sourceText("One or more dropped items use an unsupported file type.")
            case .nonFileURL, .notRegularFile, .symlinkNotAllowed:
                return GoatL10n.sourceText("Only local regular files can be attached.")
            case .emptyPayload, .invalidFileName:
                return GoatL10n.sourceText("Could not attach empty or invalid dropped item.")
            }
        }
        return nil
    }
}

public enum AdaptiveDropNormalizer {
    private static let blockedExtensions: Set<String> = [
        "app", "bat", "cmd", "com", "cpl", "dll", "dmg", "exe",
        "ipa", "jar", "lnk", "msi", "pkg", "scr", "vbs",
    ]

    private static let blockedMIMETypes: Set<String> = [
        "application/x-dosexec",
        "application/x-executable",
        "application/x-mach-binary",
        "application/x-ms-shortcut",
        "application/x-msdownload",
        "application/x-msi",
        "application/x-sharedlib",
    ]

    private static let extensionToMIME: [String: String] = [
        "c": "text/plain",
        "cc": "text/plain",
        "cpp": "text/plain",
        "css": "text/css",
        "csv": "text/csv",
        "gif": "image/gif",
        "go": "text/plain",
        "h": "text/plain",
        "heic": "image/heic",
        "heif": "image/heif",
        "html": "text/html",
        "java": "text/plain",
        "jpeg": "image/jpeg",
        "jpg": "image/jpeg",
        "js": "text/javascript",
        "json": "application/json",
        "kt": "text/plain",
        "log": "text/plain",
        "m4a": "audio/mp4",
        "md": "text/markdown",
        "mov": "video/quicktime",
        "mp3": "audio/mpeg",
        "mp4": "video/mp4",
        "pdf": "application/pdf",
        "png": "image/png",
        "py": "text/plain",
        "rs": "text/plain",
        "sh": "text/plain",
        "sql": "text/plain",
        "svg": "image/svg+xml",
        "swift": "text/plain",
        "toml": "text/plain",
        "ts": "text/plain",
        "tsx": "text/plain",
        "txt": "text/plain",
        "wav": "audio/wav",
        "webm": "video/webm",
        "webp": "image/webp",
        "xml": "application/xml",
        "yaml": "text/yaml",
        "yml": "text/yaml",
        "zip": "application/zip",
    ]

    private static let mimeToExtension: [String: String] = [
        "application/json": "json",
        "application/pdf": "pdf",
        "application/xml": "xml",
        "application/zip": "zip",
        "audio/mp4": "m4a",
        "audio/mpeg": "mp3",
        "audio/wav": "wav",
        "image/gif": "gif",
        "image/heic": "heic",
        "image/heif": "heif",
        "image/jpeg": "jpg",
        "image/png": "png",
        "image/webp": "webp",
        "text/csv": "csv",
        "text/markdown": "md",
        "text/plain": "txt",
        "video/mp4": "mp4",
        "video/quicktime": "mov",
        "video/webm": "webm",
    ]

    /// Normalizes a batch of cross-pane dropped payloads with MIME, size, signature,
    /// filename, and remaining attachment-slot safety checks.
    public static func normalize(
        payloads: [AdaptiveRawDropPayload],
        existingAttachmentCount: Int,
        policy: AdaptiveDropPolicy = .default
    ) -> AdaptiveDropBatchResult {
        let clampedExisting = max(0, existingAttachmentCount)
        let remainingTotal = max(0, policy.maxTotalAttachments - clampedExisting)
        let effectiveSlots = min(policy.maxItemsPerDrop, remainingTotal)

        var accepted: [AdaptiveNormalizedDropAttachment] = []
        var textFragments: [String] = []
        var rejected: [AdaptiveDropRejection] = []
        var truncated = false

        for (index, payload) in payloads.enumerated() {
            switch payload {
            case .text(let rawText):
                let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: nil, reason: .emptyPayload))
                    continue
                }
                let utf8Count = trimmed.utf8.count
                guard utf8Count <= policy.maxTextUTF8Bytes else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: nil,
                            reason: .exceedsByteLimit(actual: Int64(utf8Count), max: Int64(policy.maxTextUTF8Bytes))
                        )
                    )
                    continue
                }
                textFragments.append(trimmed)

            case .image(let data, let suggestedFileName, let rawMime):
                guard accepted.count < effectiveSlots else {
                    truncated = true
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: suggestedFileName,
                            reason: .exceedsAttachmentSlotLimit(remaining: effectiveSlots)
                        )
                    )
                    continue
                }
                guard !data.isEmpty else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: suggestedFileName, reason: .emptyPayload))
                    continue
                }
                if let suggestedFileName,
                   let ext = fileExtension(for: suggestedFileName),
                   isBlockedExtension(ext)
                {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: suggestedFileName,
                            reason: .blockedFileExtension(ext)
                        )
                    )
                    continue
                }
                let byteCount = Int64(data.count)
                guard byteCount <= policy.maxImageBytes else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: suggestedFileName,
                            reason: .exceedsByteLimit(actual: byteCount, max: policy.maxImageBytes)
                        )
                    )
                    continue
                }
                guard let sniffedMIME = sniffImageMIME(from: data) else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: suggestedFileName,
                            reason: .invalidImageSignature
                        )
                    )
                    continue
                }
                let declaredMIME = normalizeMIMEType(rawMime)
                let finalMIME: String
                if sniffedMIME == "image/heic", declaredMIME == "image/heif" {
                    finalMIME = "image/heif"
                } else {
                    finalMIME = sniffedMIME
                }
                guard isSupportedMIMEType(finalMIME, kind: .image) else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: suggestedFileName,
                            reason: .unsupportedMIMEType(finalMIME)
                        )
                    )
                    continue
                }
                let cleanName = sanitizeFileName(
                    suggestedFileName,
                    defaultBaseName: "dropped-image-\(index + 1)",
                    mimeType: finalMIME
                )
                accepted.append(
                    AdaptiveNormalizedDropAttachment(
                        id: "drop-img-\(index)-\(cleanName)",
                        kind: .image,
                        fileName: cleanName,
                        mimeType: finalMIME,
                        byteCount: byteCount,
                        sourceURL: nil,
                        inlineData: data
                    )
                )

            case .fileData(let data, let rawFileName, let rawMime):
                guard accepted.count < effectiveSlots else {
                    truncated = true
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: rawFileName,
                            reason: .exceedsAttachmentSlotLimit(remaining: effectiveSlots)
                        )
                    )
                    continue
                }
                guard !data.isEmpty else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: rawFileName, reason: .emptyPayload))
                    continue
                }
                let ext = fileExtension(for: rawFileName)
                if let ext, isBlockedExtension(ext) {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: rawFileName,
                            reason: .blockedFileExtension(ext)
                        )
                    )
                    continue
                }
                let byteCount = Int64(data.count)
                guard byteCount <= policy.maxFileBytes else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: rawFileName,
                            reason: .exceedsByteLimit(actual: byteCount, max: policy.maxFileBytes)
                        )
                    )
                    continue
                }
                let resolvedMIME = resolveFileMIME(rawMime: rawMime, fileName: rawFileName, sniffedBytes: data)
                let finalMIME: String
                if resolvedMIME.hasPrefix("image/") {
                    guard resolvedMIME != "image/svg+xml" else {
                        rejected.append(
                            AdaptiveDropRejection(
                                itemIndex: index,
                                fileName: rawFileName,
                                reason: .unsupportedMIMEType(resolvedMIME)
                            )
                        )
                        continue
                    }
                    guard let sniffedImage = sniffImageMIME(from: data) else {
                        rejected.append(
                            AdaptiveDropRejection(
                                itemIndex: index,
                                fileName: rawFileName,
                                reason: .invalidImageSignature
                            )
                        )
                        continue
                    }
                    finalMIME = (sniffedImage == "image/heic" && resolvedMIME == "image/heif") ? "image/heif" : sniffedImage
                } else {
                    finalMIME = resolvedMIME
                }
                guard isSupportedMIMEType(finalMIME, kind: .file) else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: rawFileName,
                            reason: .unsupportedMIMEType(finalMIME)
                        )
                    )
                    continue
                }
                let cleanName = sanitizeFileName(rawFileName, defaultBaseName: "dropped-file-\(index + 1)", mimeType: finalMIME)
                accepted.append(
                    AdaptiveNormalizedDropAttachment(
                        id: "drop-data-\(index)-\(cleanName)",
                        kind: finalMIME.hasPrefix("image/") ? .image : .file,
                        fileName: cleanName,
                        mimeType: finalMIME,
                        byteCount: byteCount,
                        sourceURL: nil,
                        inlineData: data
                    )
                )

            case .file(let url, let rawFileName, let rawMime, let byteSize, let isRegularFile, let isSymbolicLink):
                let candidateName = rawFileName ?? url.lastPathComponent
                guard accepted.count < effectiveSlots else {
                    truncated = true
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: candidateName,
                            reason: .exceedsAttachmentSlotLimit(remaining: effectiveSlots)
                        )
                    )
                    continue
                }
                guard url.isFileURL else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: candidateName, reason: .nonFileURL))
                    continue
                }
                guard !isSymbolicLink else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: candidateName, reason: .symlinkNotAllowed))
                    continue
                }
                guard isRegularFile else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: candidateName, reason: .notRegularFile))
                    continue
                }
                if let blockedExt = blockedExtension(in: [candidateName, url.lastPathComponent]) {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: candidateName,
                            reason: .blockedFileExtension(blockedExt)
                        )
                    )
                    continue
                }
                let size = byteSize ?? 0
                guard size > 0 else {
                    rejected.append(AdaptiveDropRejection(itemIndex: index, fileName: candidateName, reason: .emptyPayload))
                    continue
                }
                guard size <= policy.maxFileBytes else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: candidateName,
                            reason: .exceedsByteLimit(actual: size, max: policy.maxFileBytes)
                        )
                    )
                    continue
                }
                let mime = resolveFileMIME(rawMime: rawMime, fileName: candidateName, sniffedBytes: nil)
                guard isSupportedMIMEType(mime, kind: .file) else {
                    rejected.append(
                        AdaptiveDropRejection(
                            itemIndex: index,
                            fileName: candidateName,
                            reason: .unsupportedMIMEType(mime)
                        )
                    )
                    continue
                }
                let cleanName = sanitizeFileName(candidateName, defaultBaseName: "dropped-file-\(index + 1)", mimeType: mime)
                accepted.append(
                    AdaptiveNormalizedDropAttachment(
                        id: "drop-file-\(index)-\(cleanName)",
                        kind: mime.hasPrefix("image/") ? .image : .file,
                        fileName: cleanName,
                        mimeType: mime,
                        byteCount: size,
                        sourceURL: url,
                        inlineData: nil
                    )
                )
            }
        }

        return AdaptiveDropBatchResult(
            accepted: accepted,
            insertedTextFragments: textFragments,
            rejected: rejected,
            wasTruncatedBySlotLimit: truncated
        )
    }

    public static func sanitizeFileName(_ raw: String?, defaultBaseName: String, mimeType: String) -> String {
        let baseComponent: String
        if let raw {
            let unified = raw.replacingOccurrences(of: "\\", with: "/")
            baseComponent = unified.split(separator: "/").last.map(String.init) ?? ""
        } else {
            baseComponent = ""
        }

        let filtered = baseComponent.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F && scalar != "/" && scalar != "\\"
        }
        var cleaned = String(String.UnicodeScalarView(filtered))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        while cleaned.hasPrefix(".") {
            cleaned.removeFirst()
        }
        cleaned = cleaned.replacingOccurrences(of: "..", with: "_")

        if cleaned.isEmpty {
            if let ext = mimeToExtension[mimeType] {
                return "\(defaultBaseName).\(ext)"
            }
            return defaultBaseName
        }

        if cleaned.utf8.count > 120 {
            let ext = fileExtension(for: cleaned)
            let suffix = ext.map { ".\($0)" } ?? ""
            if !suffix.isEmpty && suffix.utf8.count < 120 {
                let stem = String(cleaned.dropLast(suffix.count))
                let budget = 120 - suffix.utf8.count
                var kept = ""
                var used = 0
                for scalar in stem.unicodeScalars {
                    let bytes = String(scalar).utf8.count
                    if used + bytes > budget { break }
                    kept.unicodeScalars.append(scalar)
                    used += bytes
                }
                cleaned = kept.isEmpty ? String(suffix.prefix(120)) : (kept + suffix)
            } else {
                var kept = ""
                var used = 0
                for scalar in cleaned.unicodeScalars {
                    let bytes = String(scalar).utf8.count
                    if used + bytes > 120 { break }
                    kept.unicodeScalars.append(scalar)
                    used += bytes
                }
                cleaned = kept
            }
        }
        return cleaned
    }

    public static func normalizeMIMEType(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let base = raw
            .split(separator: ";", maxSplits: 1)
            .first
            .map(String.init)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        guard !base.isEmpty, base.contains("/") else { return nil }
        return base
    }

    public static func isBlockedExtension(_ ext: String) -> Bool {
        blockedExtensions.contains(ext.lowercased())
    }

    public static func isSupportedMIMEType(_ mime: String, kind: AdaptiveDropKind) -> Bool {
        let normalized = mime.lowercased()
        if blockedMIMETypes.contains(normalized) {
            return false
        }
        switch kind {
        case .image:
            return normalized.hasPrefix("image/") && normalized != "image/svg+xml"
        case .file:
            if normalized == "image/svg+xml" {
                return false
            }
            if normalized.hasPrefix("image/") || normalized.hasPrefix("text/") || normalized.hasPrefix("audio/") || normalized.hasPrefix("video/") {
                return true
            }
            return normalized == "application/pdf"
                || normalized == "application/json"
                || normalized == "application/xml"
                || normalized == "application/zip"
                || normalized == "application/octet-stream"
        case .text:
            return normalized.hasPrefix("text/")
        }
    }

    /// Sniffs canonical image headers (PNG, JPEG, GIF, WebP, HEIC/HEIF/AVIF) to reject spoofed payloads.
    public static func sniffImageMIME(from data: Data) -> String? {
        guard data.count >= 4 else { return nil }
        let bytes = Array(data.prefix(12))
        // PNG: 89 50 4E 47 0D 0A 1A 0A
        if bytes.count >= 8,
           bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47,
           bytes[4] == 0x0D, bytes[5] == 0x0A, bytes[6] == 0x1A, bytes[7] == 0x0A
        {
            return "image/png"
        }
        // JPEG: FF D8 FF
        if bytes[0] == 0xFF, bytes[1] == 0xD8, bytes[2] == 0xFF {
            return "image/jpeg"
        }
        // GIF: GIF87a / GIF89a
        if bytes.count >= 6,
           bytes[0] == 0x47, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x38,
           (bytes[4] == 0x37 || bytes[4] == 0x39), bytes[5] == 0x61
        {
            return "image/gif"
        }
        // WebP: RIFF....WEBP
        if bytes.count >= 12,
           bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
           bytes[8] == 0x57, bytes[9] == 0x45, bytes[10] == 0x42, bytes[11] == 0x50
        {
            return "image/webp"
        }
        // ISO BMFF HEIC/HEIF/AVIF: ....ftyp
        if bytes.count >= 12,
           bytes[4] == 0x66, bytes[5] == 0x74, bytes[6] == 0x79, bytes[7] == 0x70
        {
            let brand = String(bytes: bytes[8..<12], encoding: .ascii)?.lowercased() ?? ""
            if brand.hasPrefix("hei") || brand.hasPrefix("hev") || brand == "mif1" || brand == "msf1" {
                return "image/heic"
            }
            if brand == "avif" || brand == "avis" {
                return "image/avif"
            }
        }
        return nil
    }

    private static func blockedExtension(in names: [String]) -> String? {
        for name in names {
            if let ext = fileExtension(for: name), isBlockedExtension(ext) {
                return ext
            }
        }
        return nil
    }

    private static func fileExtension(for fileName: String) -> String? {
        let base = fileName.replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map(String.init) ?? fileName
        guard let dot = base.lastIndex(of: "."), dot != base.startIndex else { return nil }
        let ext = String(base[base.index(after: dot)...]).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return ext.isEmpty ? nil : ext
    }

    private static func resolveFileMIME(rawMime: String?, fileName: String, sniffedBytes: Data?) -> String {
        if let declared = normalizeMIMEType(rawMime), declared != "application/octet-stream" {
            return declared
        }
        if let sniffedBytes, let sniffedImage = sniffImageMIME(from: sniffedBytes) {
            return sniffedImage
        }
        if let ext = fileExtension(for: fileName), let mapped = extensionToMIME[ext] {
            return mapped
        }
        return "application/octet-stream"
    }
}
