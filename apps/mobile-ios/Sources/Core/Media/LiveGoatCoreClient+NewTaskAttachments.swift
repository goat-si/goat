import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Typed `BlobRef` matching `crates/goat2-contracts/src/turn_item/types.rs:104-112`.
struct UploadedAttachmentBlobRef: Sendable, Equatable {
    let path: String
    let sizeBytes: UInt64

    func wireDictionary() -> [String: Any] {
        ["path": path, "sizeBytes": sizeBytes]
    }
}

/// Verified host `ChatAttachmentInput` wire metadata cached after a Pen-authenticated upload.
struct UploadedAttachmentWireMetadata: Sendable, Equatable {
    let type: String
    let id: String
    let name: String
    let mimeType: String
    let sizeBytes: UInt64
    let blob: UploadedAttachmentBlobRef?

    func wireDictionary() -> [String: Any] {
        var dict: [String: Any] = [
            "type": type,
            "id": id,
            "name": name,
            "mimeType": mimeType,
            "sizeBytes": sizeBytes,
        ]
        if let blob {
            dict["blob"] = blob.wireDictionary()
        }
        return dict
    }
}

/// Closed-contract attachment upload & validation helpers matching `crates/goat2-contracts/src/attachment_upload.rs`
/// and `ChatAttachmentInput` (`crates/goat2-contracts/src/subscribe.rs`).
extension LiveGoatCoreClient {
    private static let supportedImageWireMimeTypes: Set<String> = [
        "image/gif",
        "image/jpeg",
        "image/png",
        "image/webp",
    ]
    static let maxAttachmentsPerInput = 100
    static let maxImageUploadBytes: UInt64 = 10_485_760
    static let maxImageBytesPerInput: UInt64 = 80 * 1024 * 1024
    static let maxFileUploadBytes: UInt64 = 52_428_800
    private static let maxAttachmentNameUTF16 = 255
    private static let maxAttachmentMimeUTF16 = 100
    private static let maxAttachmentIDUTF16 = 256
    private static let maxUploadPathBytes = 4_096
    private static let uploadPathPrefix = "/api/attachments/upload/"

    public func uploadDraftAttachment(
        transportEnvironmentId: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        let uploaded = try await uploadComposerAttachment(
            transportEnvironmentID: transportEnvironmentId,
            threadID: nil,
            attachment: attachment,
            progress: progress
        )
        return NewTaskUploadedAttachment(
            id: attachment.id,
            uploadedAttachmentId: uploaded.metadata.id,
            transportEnvironmentId: uploaded.transportEnvironmentID,
            fileName: uploaded.metadata.name,
            mimeType: uploaded.metadata.mimeType
        )
    }

    /// Pre-validates per-input attachment count and aggregate image-byte caps before starting Pen HTTP uploads.
    static func prevalidateAttachmentsForInput(_ attachments: [ComposerAttachmentItem]) throws {
        guard attachments.count <= maxAttachmentsPerInput else {
            throw GoatCoreError.rpcFailure(
                message: "Cannot attach more than \(maxAttachmentsPerInput) files in a single message."
            )
        }
        var totalImageBytes: UInt64 = 0
        for item in attachments {
            let fileURL = resolveLocalAttachmentFileURL(from: item.localURI)
            let sizeBytes = try regularFileSizeBytes(at: fileURL, name: item.fileName)
            let isHEIC = isHEICImage(mimeType: item.mimeType, fileName: item.fileName, localURI: item.localURI)
            if isHEIC {
                // HEIC will be transcoded to JPEG/PNG and re-checked against maxImageUploadBytes during upload.
                guard sizeBytes <= maxFileUploadBytes else {
                    throw GoatCoreError.rpcFailure(
                        message: "Attachment '\(item.fileName)' exceeds the host upload size limit."
                    )
                }
                continue
            }
            let classified = try classifyAttachmentUpload(attachment: item, sizeBytes: sizeBytes)
            if classified.wireType == "image" {
                let (nextTotal, overflow) = totalImageBytes.addingReportingOverflow(sizeBytes)
                guard !overflow, nextTotal <= maxImageBytesPerInput else {
                    throw GoatCoreError.rpcFailure(
                        message: "Attached images exceed the 80 MB per-message limit."
                    )
                }
                totalImageBytes = nextTotal
            }
        }
    }

    func uploadComposerAttachment(
        transportEnvironmentID: String,
        threadID: String?,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> (transportEnvironmentID: String, metadata: UploadedAttachmentWireMetadata, localPreviewData: Data?) {
        try Task.checkCancellation()
        let envID = try requireExplicitEnvironmentID(transportEnvironmentID)
        let (machine, socket) = try lock.withLock { () throws -> (PersistedPairedMachineRecord, String) in
            guard let machine = pairedMachines[envID],
                  let socket = socketIDByEnv[envID],
                  !revokedEnvIDs.contains(envID) else {
                throw GoatCoreError.environmentOffline(environmentID: envID)
            }
            return (machine, socket)
        }

        let originalURL = Self.resolveLocalAttachmentFileURL(from: attachment.localURI)
        let originalSizeBytes = try Self.regularFileSizeBytes(at: originalURL, name: attachment.fileName)

        // Transcode iPhone HEIC/HEIF camera-roll photos to JPEG (or PNG when alpha is present)
        // so the host accepts them as `type: "image"` matching RN `renderComposerPhoto`.
        var uploadURL = originalURL
        var uploadAttachment = attachment
        var sizeBytes = originalSizeBytes
        var temporaryTranscodedURL: URL?
        defer {
            if let temp = temporaryTranscodedURL {
                try? FileManager.default.removeItem(at: temp)
            }
        }
        if Self.isHEICImage(mimeType: attachment.mimeType, fileName: attachment.fileName, localURI: attachment.localURI),
           originalSizeBytes <= Self.maxFileUploadBytes,
           let transcoded = Self.transcodeHEICForUpload(from: originalURL, originalName: attachment.fileName) {
            temporaryTranscodedURL = transcoded.url
            uploadURL = transcoded.url
            sizeBytes = transcoded.sizeBytes
            uploadAttachment = ComposerAttachmentItem(
                id: attachment.id,
                fileName: transcoded.fileName,
                mimeType: transcoded.mimeType,
                sizeLabel: attachment.sizeLabel,
                localURI: transcoded.url.absoluteString
            )
        }

        let classified = try Self.classifyAttachmentUpload(attachment: uploadAttachment, sizeBytes: sizeBytes)

        progress(0.05)
        var uploadSpec: [String: Any] = [
            "attachment": [
                "type": classified.wireType,
                "name": classified.name,
                "mimeType": classified.mimeType,
                "sizeBytes": sizeBytes,
            ]
        ]
        if let rawThreadID = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !rawThreadID.isEmpty {
            uploadSpec["threadId"] = rawThreadID
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "create_attachment_upload_url",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(uploadSpec),
            clientRequestID: UUID().uuidString
        )
        try Task.checkCancellation()
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let uploadObj = root["attachmentUpload"] as? [String: Any],
              let attachmentID = (uploadObj["attachmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !attachmentID.isEmpty,
              attachmentID.utf16.count <= Self.maxAttachmentIDUTF16,
              let relativeURL = uploadObj["relativeUrl"] as? String,
              Self.isValidAttachmentUploadPath(relativeURL) else {
            throw GoatCoreError.rpcFailure(message: "Host returned an invalid attachment upload target.")
        }

        // Recheck pairing, socket identity, and revocation after the await before uploading bytes.
        guard lock.withLock({
            pairedMachines[envID] == machine
                && socketIDByEnv[envID] == socket
                && !revokedEnvIDs.contains(envID)
        }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }

        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
            for: machine,
            bridge: bridge,
            store: machineStore
        )
        let relays = LiveGoatCoreClientPairing.resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: bridge.compiledRelays()
        ).relays
        let uploadReq = PenHttpUploadRequest(
            requestID: "attach-\(UUID().uuidString)",
            nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            relays: relays,
            direct: machine.direct,
            service: "goat2",
            method: "POST",
            path: relativeURL,
            headers: ["Content-Type": classified.mimeType],
            sourcePath: uploadURL.path,
            timeoutMs: 120_000
        )
        connectionRecovery.link.noteUpload(environmentID: envID, begins: true)
        defer { connectionRecovery.link.noteUpload(environmentID: envID, begins: false) }
        let response = try await bridge.penHttpUpload(request: uploadReq) { bytesSent, totalBytes in
            guard totalBytes > 0 else { return }
            let ratio = min(0.99, max(0.05, Double(bytesSent) / Double(totalBytes)))
            progress(ratio)
        }
        try Task.checkCancellation()
        guard lock.withLock({
            pairedMachines[envID] == machine
                && socketIDByEnv[envID] == socket
                && !revokedEnvIDs.contains(envID)
        }) else {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        guard (200..<300).contains(response.status) else {
            throw GoatCoreError.rpcFailure(message: "Attachment upload failed (HTTP \(response.status)).")
        }
        progress(1.0)

        let bodyObj = LiveGoatCoreClientProjections.parseJSONObject(response.body)
        let resolvedType: String = {
            if let wire = (bodyObj?["type"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               wire == "image" || wire == "file" {
                return wire
            }
            return classified.wireType
        }()
        let resolvedID = Self.nonEmptyTrimmed(bodyObj?["id"]) ?? attachmentID
        let resolvedName = Self.nonEmptyTrimmed(bodyObj?["name"]) ?? classified.name
        let resolvedMimeType = Self.nonEmptyTrimmed(bodyObj?["mimeType"]) ?? classified.mimeType
        let resolvedSizeBytes = Self.parsePositiveUInt64(bodyObj?["sizeBytes"]) ?? sizeBytes
        let resolvedBlob = Self.parseBlobRef(bodyObj?["blob"] as? [String: Any])
        let metadata = UploadedAttachmentWireMetadata(
            type: resolvedType,
            id: resolvedID,
            name: resolvedName,
            mimeType: resolvedMimeType,
            sizeBytes: resolvedSizeBytes,
            blob: resolvedBlob
        )
        lock.withLock {
            uploadedAttachmentsByKey[Self.uploadedAttachmentKey(environmentID: envID, attachmentID: resolvedID)] = metadata
        }
        // Only read preview bytes into memory for bounded images (<= 10 MiB), never for large files.
        let previewData: Data? = (resolvedType == "image" && sizeBytes <= Self.maxImageUploadBytes)
            ? (try? Data(contentsOf: uploadURL))
            : nil
        if let previewData {
            cacheUploadedAttachmentPreview(environmentID: envID, attachmentID: resolvedID, data: previewData)
        }
        return (transportEnvironmentID: envID, metadata: metadata, localPreviewData: previewData)
    }

    func cachedUploadedAttachmentMetadata(
        environmentID: String,
        uploadedAttachmentID: String
    ) -> UploadedAttachmentWireMetadata? {
        lock.withLock {
            uploadedAttachmentsByKey[Self.uploadedAttachmentKey(environmentID: environmentID, attachmentID: uploadedAttachmentID)]
        }
    }

    static func uploadedAttachmentKey(environmentID: String, attachmentID: String) -> String {
        "\(environmentID)::\(attachmentID)"
    }

    static func resolveLocalAttachmentFileURL(from rawURI: String) -> URL {
        let trimmed = rawURI.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = URL(string: trimmed), parsed.isFileURL {
            return parsed
        }
        return URL(fileURLWithPath: trimmed)
    }

    /// Reads file size via filesystem metadata without loading bytes into RAM.
    static func regularFileSizeBytes(at url: URL, name: String) throws -> UInt64 {
        guard url.isFileURL, FileManager.default.fileExists(atPath: url.path) else {
            throw GoatCoreError.rpcFailure(message: "Attachment '\(name)' could not be read.")
        }
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true else {
            throw GoatCoreError.rpcFailure(message: "Attachment '\(name)' is not a regular file.")
        }
        let size: Int64
        if let fileSize = values.fileSize {
            size = Int64(fileSize)
        } else if let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
                  let num = attrs[.size] as? NSNumber {
            size = num.int64Value
        } else {
            size = 0
        }
        guard size >= 1 else {
            throw GoatCoreError.rpcFailure(message: "Cannot upload an empty attachment.")
        }
        return UInt64(size)
    }

    static func isHEICImage(mimeType: String, fileName: String, localURI: String) -> Bool {
        let baseMime = ComposerAttachmentPresentation.normalizedBaseMimeType(mimeType)
        if baseMime == "image/heic" || baseMime == "image/heif" {
            return true
        }
        for candidate in [fileName, localURI] {
            let ext = URL(fileURLWithPath: candidate).pathExtension.lowercased()
            if ext == "heic" || ext == "heif" {
                return true
            }
        }
        return false
    }

    private static func transcodeHEICForUpload(
        from sourceURL: URL,
        originalName: String
    ) -> (url: URL, fileName: String, mimeType: String, sizeBytes: UInt64)? {
        guard let source = CGImageSourceCreateWithURL(sourceURL as CFURL, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            return nil
        }
        let hasAlpha: Bool = {
            switch cgImage.alphaInfo {
            case .first, .last, .premultipliedFirst, .premultipliedLast, .alphaOnly:
                return true
            default:
                return false
            }
        }()
        let targetType: UTType = hasAlpha ? .png : .jpeg
        let targetExt = hasAlpha ? "png" : "jpg"
        let targetMime = hasAlpha ? "image/png" : "image/jpeg"
        let baseName = URL(fileURLWithPath: originalName).deletingPathExtension().lastPathComponent
        let cleanBase = baseName.isEmpty ? "photo" : baseName
        let outputName = "\(cleanBase).\(targetExt)"
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-heic-upload", isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let destURL = dir.appendingPathComponent("\(UUID().uuidString).\(targetExt)")
            guard let dest = CGImageDestinationCreateWithURL(
                destURL as CFURL,
                targetType.identifier as CFString,
                1,
                nil
            ) else {
                return nil
            }
            var props: [CFString: Any] = hasAlpha ? [:] : [kCGImageDestinationLossyCompressionQuality: 0.9]
            if let sourceProps = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
               let orientation = sourceProps[kCGImagePropertyOrientation] {
                props[kCGImagePropertyOrientation] = orientation
            }
            CGImageDestinationAddImage(dest, cgImage, props as CFDictionary)
            guard CGImageDestinationFinalize(dest) else {
                try? FileManager.default.removeItem(at: destURL)
                return nil
            }
            let size = try regularFileSizeBytes(at: destURL, name: outputName)
            guard size <= maxImageUploadBytes else {
                try? FileManager.default.removeItem(at: destURL)
                return nil
            }
            return (url: destURL, fileName: outputName, mimeType: targetMime, sizeBytes: size)
        } catch {
            return nil
        }
    }

    /// Mirrors `crates/goat2-contracts/src/attachment_upload.rs:143-154` (`valid_upload_path`) 1:1.
    static func isValidAttachmentUploadPath(_ path: String) -> Bool {
        guard path.hasPrefix(uploadPathPrefix),
              path.utf8.count <= maxUploadPathBytes else {
            return false
        }
        let token = String(path.dropFirst(uploadPathPrefix.count))
        guard !token.isEmpty, token != ".", token != ".." else {
            return false
        }
        return token.utf8.allSatisfy { byte in
            (byte >= 48 && byte <= 57) // 0-9
                || (byte >= 65 && byte <= 90) // A-Z
                || (byte >= 97 && byte <= 122) // a-z
                || byte == 95 // _
                || byte == 46 // .
                || byte == 45 // -
        }
    }

    static func classifyAttachmentUpload(
        attachment: ComposerAttachmentItem,
        sizeBytes: UInt64
    ) throws -> (wireType: String, name: String, mimeType: String) {
        let trimmedName = attachment.fileName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty, trimmedName.utf16.count <= maxAttachmentNameUTF16 else {
            throw GoatCoreError.rpcFailure(message: "Invalid attachment name.")
        }
        let rawMime = attachment.mimeType.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedMime = rawMime.isEmpty ? "application/octet-stream" : rawMime
        guard normalizedMime.utf16.count <= maxAttachmentMimeUTF16 else {
            throw GoatCoreError.rpcFailure(message: "Invalid attachment MIME type.")
        }
        guard sizeBytes >= 1 else {
            throw GoatCoreError.rpcFailure(message: "Cannot upload an empty attachment.")
        }
        let inferredImageMime = ComposerAttachmentPresentation.inferredSupportedImageWireMimeType(
            mimeType: normalizedMime,
            fileName: trimmedName,
            localURI: attachment.localURI
        )
        let isContractImage = inferredImageMime != nil && supportedImageWireMimeTypes.contains(inferredImageMime!)
        let maxSize = isContractImage ? maxImageUploadBytes : maxFileUploadBytes
        guard sizeBytes <= maxSize else {
            throw GoatCoreError.rpcFailure(message: "Attachment '\(trimmedName)' exceeds the host upload size limit.")
        }
        return (
            wireType: isContractImage ? "image" : "file",
            name: trimmedName,
            mimeType: inferredImageMime ?? normalizedMime
        )
    }

    private static func nonEmptyTrimmed(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func parsePositiveUInt64(_ raw: Any?) -> UInt64? {
        if let num = raw as? UInt64 {
            return num >= 1 ? num : nil
        }
        if let num = raw as? NSNumber {
            guard CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
            let val = num.int64Value
            return val >= 1 ? UInt64(val) : nil
        }
        return nil
    }

    private static func parseBlobRef(_ raw: [String: Any]?) -> UploadedAttachmentBlobRef? {
        guard let raw,
              let path = nonEmptyTrimmed(raw["path"]),
              let sizeBytes = parsePositiveUInt64(raw["sizeBytes"]) else {
            return nil
        }
        return UploadedAttachmentBlobRef(path: path, sizeBytes: sizeBytes)
    }
}
