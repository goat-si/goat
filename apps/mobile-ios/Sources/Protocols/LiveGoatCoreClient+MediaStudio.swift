import Foundation

/// Live Media Studio bindings on `LiveGoatCoreClient`, backed by Noise-authenticated Pen HTTP
/// (`/api/media-gen/*`, matching RN `apps/mobile/src/features/media-gen/api.ts`).
extension LiveGoatCoreClient {
    /// Rust `MAX_HTTP_TIMEOUT_MS` ceiling in `crates/goat2-mobile-transport/src/svc/http_pool.rs:66`.
    static let mediaStudioGenerateTimeoutMs: UInt64 = 120_000

    private struct MediaStudioHttpTarget {
        let transportEnvironmentID: String
        let remoteMachineNodeID: String?
        let remoteMachineLabel: String?
    }

    private func resolveMediaStudioHttpTarget(environmentId: String) throws -> MediaStudioHttpTarget {
        let trimmed = environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            let (isDirect, connectedTransports) = lock.withLock {
                (
                    pairedMachines[trimmed] != nil,
                    Set(socketIDByEnv.keys.filter { !revokedEnvIDs.contains($0) && pairedMachines[$0] != nil })
                )
            }
            if !isDirect,
               let peer = frames.catalog.fleetPeer(nodeID: trimmed, connectedTransports: connectedTransports) {
                return MediaStudioHttpTarget(
                    transportEnvironmentID: peer.transportEnvironmentID,
                    remoteMachineNodeID: peer.nodeID,
                    remoteMachineLabel: peer.label
                )
            }
        }
        let envID = try resolveEnvironmentID(explicit: trimmed.isEmpty ? nil : trimmed)
        return MediaStudioHttpTarget(
            transportEnvironmentID: envID,
            remoteMachineNodeID: nil,
            remoteMachineLabel: nil
        )
    }

    private func requireDirectMediaStudioEnvironmentID(environmentId: String) throws -> String {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        if let remoteID = target.remoteMachineNodeID {
            let label = target.remoteMachineLabel?.trimmingCharacters(in: .whitespacesAndNewlines)
            let display = (label?.isEmpty == false) ? label! : remoteID
            throw GoatCoreError.rpcFailure(message: "Pair directly with \(display) to use this Media Studio action.")
        }
        return target.transportEnvironmentID
    }

    static func appendingMediaMachineQuery(_ path: String, machineNodeID: String?) -> String {
        guard let machineNodeID = machineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !machineNodeID.isEmpty,
              let encoded = encodeURLComponent(machineNodeID) else {
            return path
        }
        if let components = URLComponents(string: path),
           components.queryItems?.contains(where: { $0.name == "machine" }) == true {
            return path
        }
        let separator = path.contains("?") ? "&" : "?"
        return "\(path)\(separator)machine=\(encoded)"
    }

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        let path = Self.appendingMediaMachineQuery(
            "/api/media-gen/capabilities",
            machineNodeID: target.remoteMachineNodeID
        )
        let root = try await performPenHttpJSON(
            environmentID: target.transportEnvironmentID,
            method: "GET",
            path: path
        )
        return Self.parseMediaCapabilities(root)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        var queryItems: [String] = ["limit=\(query.limit)"]
        if let kind = query.kindFilter {
            queryItems.append("kind=\(kind.rawValue)")
        }
        if let saved = query.savedOnly {
            queryItems.append("saved=\(saved ? "true" : "false")")
        }
        if let cursor = query.cursor, !cursor.isEmpty,
           let encoded = Self.encodeURLComponent(cursor) {
            queryItems.append("cursor=\(encoded)")
        }
        let path = Self.appendingMediaMachineQuery(
            "/api/media-gen/library?\(queryItems.joined(separator: "&"))",
            machineNodeID: target.remoteMachineNodeID
        )
        let root = try await performPenHttpJSON(
            environmentID: target.transportEnvironmentID,
            method: "GET",
            path: path
        )
        let rawItems = (root["items"] as? [[String: Any]]) ?? []
        let items = rawItems.compactMap(Self.parseMediaLibraryItem)
        let nextCursor = (root["nextCursor"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let total = (root["total"] as? Int) ?? items.count
        return MediaLibraryPage(items: items, nextCursor: nextCursor, total: total)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encodedID = Self.encodeURLComponent(itemId) ?? itemId
        let root = try await performPenHttpJSON(
            environmentID: envID,
            method: "PATCH",
            path: "/api/media-gen/library/\(encodedID)",
            body: ["saved": saved]
        )
        if let parsed = Self.parseMediaLibraryItem((root["item"] as? [String: Any]) ?? root) {
            return parsed
        }
        throw GoatCoreError.rpcFailure(message: "Invalid media library update response.")
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encodedID = Self.encodeURLComponent(itemId) ?? itemId
        _ = try await performPenHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/media-gen/library/\(encodedID)/delete"
        )
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        let transportEnvID: String
        let path: String
        var body: [String: Any] = [:]
        switch request {
        case .generateImage(let args):
            let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
            transportEnvID = target.transportEnvironmentID
            path = Self.appendingMediaMachineQuery(
                "/api/media-gen/generate-image",
                machineNodeID: target.remoteMachineNodeID
            )
            body["prompt"] = args.prompt
            body["model"] = args.model
            if let provider = args.provider { body["provider"] = provider }
            if !args.referenceImages.isEmpty { body["referenceImages"] = args.referenceImages }
            if let ratio = args.aspectRatio { body["aspectRatio"] = ratio }
            if let res = args.resolution { body["resolution"] = res }
            if let fmt = args.outputFormat { body["outputFormat"] = fmt }
            if args.transparentBackground { body["transparentBackground"] = true }
            if let out = args.outputPath { body["outputPath"] = out }
            if let reqID = args.clientRequestId { body["clientRequestId"] = reqID }
        case .editImage(let args):
            transportEnvID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
            path = "/api/media-gen/edit-image"
            body["prompt"] = args.prompt
            body["model"] = args.model
            if let provider = args.provider { body["provider"] = provider }
            if !args.referenceImages.isEmpty { body["referenceImages"] = args.referenceImages }
            if let ratio = args.aspectRatio { body["aspectRatio"] = ratio }
            if let res = args.resolution { body["resolution"] = res }
            if let mask = args.maskPath { body["maskPath"] = mask }
            if let fmt = args.outputFormat { body["outputFormat"] = fmt }
            if args.transparentBackground { body["transparentBackground"] = true }
            if let out = args.outputPath { body["outputPath"] = out }
            if let reqID = args.clientRequestId { body["clientRequestId"] = reqID }
        case .generateVideo(let args):
            transportEnvID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
            path = "/api/media-gen/generate-video"
            body["prompt"] = args.prompt
            body["model"] = args.model
            if let provider = args.provider { body["provider"] = provider }
            if let img = args.imagePath { body["imagePath"] = img }
            if !args.referenceImages.isEmpty { body["referenceImages"] = args.referenceImages }
            if let dur = args.durationSeconds { body["durationSeconds"] = dur }
            if let ratio = args.aspectRatio { body["aspectRatio"] = ratio }
            if let res = args.resolution { body["resolution"] = res }
            if let audio = args.audio { body["audio"] = audio }
            if let out = args.outputPath { body["outputPath"] = out }
            if let reqID = args.clientRequestId { body["clientRequestId"] = reqID }
        }
        let root = try await performPenHttpJSON(
            environmentID: transportEnvID,
            method: "POST",
            path: path,
            body: body,
            timeoutMs: Self.mediaStudioGenerateTimeoutMs
        )
        return MediaGenerationResult(
            libraryItemId: root["libraryItemId"] as? String,
            attachmentId: root["attachmentId"] as? String,
            url: root["url"] as? String
        )
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let req = try makePenHttpRequest(
            environmentID: envID,
            method: "POST",
            path: "/api/media-gen/inputs",
            headers: ["Accept": "application/json", "Content-Type": mimeType],
            timeoutMs: 60_000
        )
        let resp = try await bridge.penHttpUploadBytes(request: req, body: data)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(resp.body) ?? [:]
        guard (200..<300).contains(resp.status),
              let uploadedPath = parsed["path"] as? String, !uploadedPath.isEmpty else {
            let msg = ((parsed["error"] as? [String: Any])?["message"] as? String)
                ?? (parsed["message"] as? String)
                ?? "Failed to upload media input (HTTP \(resp.status))."
            throw GoatCoreError.rpcFailure(message: msg)
        }
        return MediaInputUploadResult(
            path: uploadedPath,
            mimeType: (parsed["mimeType"] as? String) ?? mimeType,
            sizeBytes: (parsed["sizeBytes"] as? Int) ?? data.count
        )
    }

    public func setMediaProviderEnabled(
        environmentId: String,
        provider: String,
        enabled: Bool
    ) async throws -> MediaCapabilitiesResponse {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encoded = Self.encodeURLComponent(provider) ?? provider
        let root = try await performPenHttpJSON(
            environmentID: envID,
            method: "PATCH",
            path: "/api/media-gen/providers/\(encoded)",
            body: ["enabled": enabled]
        )
        return Self.parseMediaCapabilities(root)
    }

    public func saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String
    ) async throws -> MediaCapabilitiesResponse {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encoded = Self.encodeURLComponent(provider) ?? provider
        let root = try await performPenHttpJSON(
            environmentID: envID,
            method: "PUT",
            path: "/api/media-gen/providers/\(encoded)/key",
            body: ["apiKey": apiKey]
        )
        return Self.parseMediaCapabilities(root)
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encoded = Self.encodeURLComponent(provider) ?? provider
        let root = try await performPenHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/media-gen/providers/\(encoded)/key/delete"
        )
        return Self.parseMediaCapabilities(root)
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        let downloaded = try await downloadMediaFile(environmentId: environmentId, path: path, fileName: nil, mimeType: nil)
        return downloaded.localFileURL
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        let normalizedPath = path.hasPrefix("/") ? path : "/\(path)"
        let requestPath = Self.appendingMediaMachineQuery(
            normalizedPath,
            machineNodeID: target.remoteMachineNodeID
        )
        let req = try makePenHttpRequest(
            environmentID: target.transportEnvironmentID,
            method: "GET",
            path: requestPath,
            timeoutMs: 60_000
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 100 * 1024 * 1024)
        guard (200..<300).contains(resp.status) else {
            throw GoatCoreError.rpcFailure(message: "Could not download media file (HTTP \(resp.status)).")
        }
        let effectiveMime = Self.nonEmptyTrimmed(mimeType) ?? Self.nonEmptyTrimmed(resp.contentType)
        let resolvedName = Self.resolveDownloadedMediaFileName(
            fileName: fileName,
            requestPath: normalizedPath,
            mimeType: effectiveMime
        )
        let cacheDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-media-studio", isDirectory: true)
        try FileManager.default.createDirectory(at: cacheDir, withIntermediateDirectories: true)
        Self.pruneTempDirectory(cacheDir, maxFiles: 32)
        let dest = cacheDir.appendingPathComponent("\(UUID().uuidString)-\(resolvedName)")
        try resp.data.write(to: dest, options: .atomic)
        return MediaDownloadedFile(
            localFileURL: dest,
            fileName: resolvedName,
            mimeType: effectiveMime
        )
    }

    static func resolveDownloadedMediaFileName(
        fileName: String?,
        requestPath: String,
        mimeType: String?
    ) -> String {
        let canonicalExt = canonicalMediaExtension(forMimeType: mimeType)
        let cleanedExplicit: String? = {
            guard let explicit = nonEmptyTrimmed(fileName) else { return nil }
            let leaf = URL(fileURLWithPath: explicit).lastPathComponent
            guard !leaf.isEmpty, leaf != ".", leaf != ".." else { return nil }
            return leaf
        }()
        let pathOnly = URLComponents(string: requestPath)?.path ?? requestPath
        let pathLeaf = URL(fileURLWithPath: pathOnly).lastPathComponent
        let baseName: String
        let synthesized: Bool
        if let cleanedExplicit {
            baseName = cleanedExplicit
            synthesized = false
        } else if !pathLeaf.isEmpty, pathLeaf != "/", pathLeaf != ".", pathLeaf != ".." {
            baseName = pathLeaf
            synthesized = false
        } else {
            baseName = "media-\(UUID().uuidString)"
            synthesized = true
        }
        if (baseName as NSString).pathExtension.isEmpty {
            if let canonicalExt {
                return "\(baseName).\(canonicalExt)"
            }
            if synthesized {
                return "\(baseName).bin"
            }
        }
        return baseName
    }

    static func canonicalMediaExtension(forMimeType rawMimeType: String?) -> String? {
        guard let raw = nonEmptyTrimmed(rawMimeType) else { return nil }
        let normalized = raw.split(separator: ";", maxSplits: 1).first
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() } ?? ""
        switch normalized {
        case "video/mp4": return "mp4"
        case "video/webm": return "webm"
        case "video/quicktime": return "mov"
        case "image/png": return "png"
        case "image/jpeg", "image/jpg": return "jpg"
        case "image/webp": return "webp"
        case "image/gif": return "gif"
        case "image/svg+xml": return "svg"
        case "image/heic": return "heic"
        case "image/heif": return "heif"
        case "audio/mpeg", "audio/mp3": return "mp3"
        case "audio/wav", "audio/x-wav": return "wav"
        case "audio/mp4", "audio/m4a": return "m4a"
        case "audio/ogg": return "ogg"
        case "audio/webm": return "weba"
        default: return nil
        }
    }

    private static func nonEmptyTrimmed(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }

    private static func encodeURLComponent(_ value: String) -> String? {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        return value.addingPercentEncoding(withAllowedCharacters: allowed)
    }

    // MARK: - Parsing

    private static func parseMediaCapabilities(_ root: [String: Any]) -> MediaCapabilitiesResponse {
        let rawModels = (root["models"] as? [[String: Any]]) ?? []
        let models: [MediaModelCapability] = rawModels.compactMap { m in
            guard let provider = m["provider"] as? String,
                  let modelId = m["modelId"] as? String else { return nil }
            let ops = ((m["operations"] as? [String]) ?? []).compactMap(MediaOperation.init(rawValue:))
            return MediaModelCapability(
                provider: provider,
                modelId: modelId,
                displayName: (m["displayName"] as? String) ?? modelId,
                routeKind: (m["routeKind"] as? String).flatMap(MediaRouteKind.init(rawValue:)),
                configured: (m["configured"] as? Bool) ?? false,
                operations: ops,
                aspectRatios: (m["aspectRatios"] as? [String]) ?? [],
                resolutions: (m["resolutions"] as? [String]) ?? [],
                durationsSeconds: (m["durationsSeconds"] as? [Int]) ?? [],
                maxReferenceImages: (m["maxReferenceImages"] as? Int) ?? 4,
                supportsFirstFrame: (m["supportsFirstFrame"] as? Bool) ?? false,
                supportsMask: (m["supportsMask"] as? Bool) ?? false,
                supportsAudio: (m["supportsAudio"] as? Bool) ?? false,
                r2vMaxResolution: m["r2vMaxResolution"] as? String
            )
        }
        let rawProviders = (root["providers"] as? [[String: Any]]) ?? []
        let providers: [MediaProviderStatus] = rawProviders.compactMap { p in
            guard let provider = p["provider"] as? String else { return nil }
            let routeKind = (p["routeKind"] as? String).flatMap(MediaRouteKind.init(rawValue:)) ?? .byok
            return MediaProviderStatus(
                provider: provider,
                displayName: (p["displayName"] as? String) ?? provider,
                routeKind: routeKind,
                enabled: (p["enabled"] as? Bool) ?? false,
                detected: (p["detected"] as? Bool) ?? false,
                hasStoredKey: (p["hasStoredKey"] as? Bool) ?? false,
                cliAuth: (p["cliAuth"] as? String).flatMap(MediaCliAuthState.init(rawValue:))
            )
        }
        return MediaCapabilitiesResponse(models: models, providers: providers)
    }

    private static func parseMediaLibraryItem(_ obj: [String: Any]) -> MediaLibraryItem? {
        guard let id = obj["id"] as? String, !id.isEmpty else { return nil }
        let kind = (obj["kind"] as? String).flatMap(MediaKind.init(rawValue:)) ?? .image
        let op = (obj["operation"] as? String).flatMap(MediaOperation.init(rawValue:)) ?? .generateImage
        return MediaLibraryItem(
            id: id,
            kind: kind,
            operation: op,
            prompt: (obj["prompt"] as? String) ?? "",
            revisedPrompt: obj["revisedPrompt"] as? String,
            provider: (obj["provider"] as? String) ?? "",
            model: (obj["model"] as? String) ?? "",
            aspectRatio: obj["aspectRatio"] as? String,
            width: obj["width"] as? Int,
            height: obj["height"] as? Int,
            durationMs: obj["durationMs"] as? Int,
            saved: (obj["saved"] as? Bool) ?? false,
            createdAtMs: LiveGoatCoreClientProjections.uint64Value(obj["createdAtMs"]).map { Int64($0) } ?? 0,
            fileName: (obj["fileName"] as? String) ?? "",
            mimeType: obj["mimeType"] as? String,
            inputPath: (obj["inputPath"] as? String) ?? "",
            url: obj["url"] as? String,
            thumbUrl: obj["thumbUrl"] as? String,
            urlsExpireAtMs: LiveGoatCoreClientProjections.uint64Value(obj["urlsExpireAtMs"]).map { Int64($0) },
            sourceItemId: obj["sourceItemId"] as? String
        )
    }
}
