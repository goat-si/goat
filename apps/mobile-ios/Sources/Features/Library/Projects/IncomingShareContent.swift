import Foundation

/// RN IncomingShareFileReader (incoming-share-model.ts:123-128): reads shared bytes and owns temporary copies.
public protocol IncomingShareFileReader: Sendable {
    func readBase64(_ uri: String) async throws -> String
    /// Releases a copy this app owns; a platform implementation ignores files it does not own
    /// (RN isOwnedSharedFile, incoming-share-model.ts:58-120).
    func removeOwnedFile(_ uri: String) async
    /// Copies a shared file into app-owned storage and returns the copy's URI; nil when the platform has no copy step.
    func persistFile(_ uri: String, name: String) async throws -> String?
    /// The file's size in bytes, or nil when unknown.
    func readSize(_ uri: String) async -> Int?
}

private func releaseOwnedShareFiles(_ reader: any IncomingShareFileReader, _ uris: [String]) async {
    var seen = Set<String>()
    for uri in uris where !uri.isEmpty && seen.insert(uri).inserted {
        await reader.removeOwnedFile(uri)
    }
}

/// RN estimateBase64ByteSize: decoded length of a base64 string.
private func estimatedBase64ByteSize(_ base64: String) -> Int {
    let padding = base64.hasSuffix("==") ? 2 : (base64.hasSuffix("=") ? 1 : 0)
    return max(0, base64.count * 3 / 4 - padding)
}

/// Builds the draft with its content (RN buildIncomingShareDraft, incoming-share-model.ts:286-460): files are copied
/// into app storage through the reader, image bytes are kept as a data URL, and the temporary copies no draft keeps
/// are released. RN fits oversized images with the composer's fitComposerImage first; that resizer belongs to the
/// composer, so an image over 10 MB is skipped here with RN's limit warning.
public func buildIncomingShareDraft(
    id: String,
    createdAtMs: Int64,
    payloads: [IncomingSharePayload],
    fileReader: any IncomingShareFileReader
) async throws -> IncomingShareDraft {
    var seen = Set<String>()
    var textParts: [String] = []
    for payload in payloads where payload.shareType == .text || payload.shareType == .url {
        let value = payload.value.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.isEmpty || seen.contains(value) { continue }
        seen.insert(value)
        textParts.append(value)
    }
    var attachments: [IncomingShareAttachment] = []
    var warnings: [String] = []
    var warnedLimit = false
    for (index, payload) in payloads.enumerated() {
        guard [.image, .file, .audio, .video].contains(payload.shareType) else { continue }
        let uri = payload.value
        // RN: incoming-share-model.ts:292-302
        if attachments.count >= IncomingShareCopy.attachmentLimit {
            if !warnedLimit {
                warnings.append(payload.shareType == .image
                    ? GoatL10n.sourceText("Only the first \(IncomingShareCopy.attachmentLimit) shared images were attached.")
                    : GoatL10n.sourceText("Only the first \(IncomingShareCopy.attachmentLimit) shared files were attached."))
                warnedLimit = true
            }
            await releaseOwnedShareFiles(fileReader, [uri])
            continue
        }
        let mime = resolvedShareMime(payload)
        let name = shareDisplayName(payload, index: index, mimeType: mime)
        if payload.shareType != .image {
            // RN: incoming-share-model.ts:309-380
            if uri.isEmpty {
                warnings.append(GoatL10n.sourceText("One shared file could not be read."))
                continue
            }
            var persisted: String?
            var retained: String?
            do {
                var size: Int?
                if let known = payload.sizeBytes { size = known } else { size = await fileReader.readSize(uri) }
                if size == nil || (size == 0 && uri.hasPrefix("content:")) {
                    if let copy = try await fileReader.persistFile(uri, name: name) {
                        persisted = copy
                        size = await fileReader.readSize(copy)
                    }
                }
                guard var sizeBytes = size else {
                    warnings.append(GoatL10n.sourceText("The size of '\(name)' could not be determined."))
                    if let persisted { await releaseOwnedShareFiles(fileReader, [persisted]) }
                    await releaseOwnedShareFiles(fileReader, [uri])
                    continue
                }
                if sizeBytes <= 0 || sizeBytes > IncomingShareCopy.fileByteLimit {
                    warnings.append(sizeBytes <= 0
                        ? GoatL10n.sourceText("'\(name)' is empty or could not be read.")
                        : GoatL10n.sourceText("'\(name)' exceeds the 50 MB attachment limit."))
                    if let persisted { await releaseOwnedShareFiles(fileReader, [persisted]) }
                    await releaseOwnedShareFiles(fileReader, [uri])
                    continue
                }
                if persisted == nil, let copy = try await fileReader.persistFile(uri, name: name) {
                    persisted = copy
                    // Android content sources can misreport size; record the stored copy's measured size.
                    if let stored = await fileReader.readSize(copy) { sizeBytes = stored }
                    if sizeBytes <= 0 || sizeBytes > IncomingShareCopy.fileByteLimit {
                        warnings.append(sizeBytes <= 0
                            ? GoatL10n.sourceText("'\(name)' is empty or could not be read.")
                            : GoatL10n.sourceText("'\(name)' exceeds the 50 MB attachment limit."))
                        await releaseOwnedShareFiles(fileReader, [copy, uri])
                        continue
                    }
                }
                let kept = persisted ?? uri
                attachments.append(IncomingShareAttachment(
                    id: "\(id)-file-\(index)",
                    type: "file",
                    name: name,
                    mimeType: mime,
                    sizeBytes: sizeBytes,
                    fileURI: kept
                ))
                retained = kept
            } catch {
                let message = (error as? any LocalizedError)?.errorDescription ?? ""
                warnings.append(message.isEmpty ? GoatL10n.sourceText("Could not read '\(name)'.") : message)
                if let persisted { await releaseOwnedShareFiles(fileReader, [persisted]) }
            }
            await releaseOwnedShareFiles(fileReader, [uri].filter { $0 != retained })
            continue
        }
        // RN: incoming-share-model.ts:382-451
        if uri.isEmpty || !mime.hasPrefix("image/") {
            warnings.append(GoatL10n.sourceText("One shared item was not a supported image."))
            await releaseOwnedShareFiles(fileReader, [uri])
            continue
        }
        if !IncomingShareCopy.imageMimes.contains(mime) {
            warnings.append(GoatL10n.sourceText("'\(name)' is not a supported image type."))
            await releaseOwnedShareFiles(fileReader, [uri])
            continue
        }
        if let known = payload.sizeBytes, known > IncomingShareCopy.imageByteLimit {
            warnings.append(GoatL10n.sourceText("'\(name)' exceeds the 10 MB attachment limit."))
            await releaseOwnedShareFiles(fileReader, [uri])
            continue
        }
        do {
            let base64 = try await fileReader.readBase64(uri)
            let sizeBytes = payload.sizeBytes ?? estimatedBase64ByteSize(base64)
            if sizeBytes <= 0 || sizeBytes > IncomingShareCopy.imageByteLimit {
                warnings.append(GoatL10n.sourceText("'\(name)' exceeds the 10 MB attachment limit."))
            } else {
                let dataURL = "data:\(mime);base64,\(base64)"
                attachments.append(IncomingShareAttachment(
                    id: "\(id)-image-\(index)",
                    type: "image",
                    name: name,
                    mimeType: mime,
                    sizeBytes: sizeBytes,
                    dataURL: dataURL,
                    // Data-backed previews outlive temporary share files and App Group entries.
                    previewURI: dataURL
                ))
            }
        } catch {
            warnings.append(GoatL10n.sourceText("Could not read '\(name)'."))
        }
        // The draft keeps the bytes, so the temporary file is released either way.
        await releaseOwnedShareFiles(fileReader, [uri])
    }
    let text = textParts.joined(separator: "\n\n")
    if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachments.isEmpty {
        throw IncomingShareError.unsupported(warnings.first ?? IncomingShareCopy.unsupportedComposer)
    }
    return IncomingShareDraft(id: id, createdAtMs: createdAtMs, text: text, attachments: attachments, warnings: warnings)
}

/// Releases the temporary files of a handoff that is not imported (RN incoming-share-inbox.ts:86-93, :102-107).
public func releaseIncomingShareHandoffFiles(_ payloads: [IncomingSharePayload], fileReader: any IncomingShareFileReader) async {
    await releaseOwnedShareFiles(
        fileReader,
        payloads.filter { [.image, .file, .audio, .video].contains($0.shareType) }.map(\.value)
    )
}

