import Foundation
import os
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Metadata returned when streaming a Pen HTTP GET response directly into a `.part` sink file
/// (`PenHttpMedia.fetch_to_sink`).
public struct PenHttpSinkResponse: Sendable, Equatable {
    public let status: Int
    public let contentType: String
    public let bytesWritten: UInt64

    public init(status: Int, contentType: String = "", bytesWritten: UInt64 = 0) {
        self.status = status
        self.contentType = contentType
        self.bytesWritten = bytesWritten
    }
}

/// Optional Pen HTTP media proxy & direct-to-file sink seam (`PAR-03` Range 206 AVPlayer streaming
/// + `RS-4` zero-RAM `.part` disk-cache fetches) implemented by `UniFFINativeClientBridge`.
public protocol PenMediaProxyBridgeProtocol: AnyObject, Sendable {
    func penHttpRegisterMediaProxyRoute(request: PenHttpRequest) async throws -> URL
    func penHttpUnregisterMediaProxyRoute(routeURL: URL)
    func penHttpFetchToFile(
        request: PenHttpRequest,
        sinkPath: String,
        maxBytes: UInt64
    ) async throws -> PenHttpSinkResponse
}

extension UniFFINativeClientBridge: PenMediaProxyBridgeProtocol {
    #if canImport(GoatClientCore)
    private final class PenMediaProxyRouteCompletionBox: PenHttpCompletion, @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<URL, any Error>?
        private var canceled = false
        private let media: PenHttpMedia

        init(_ continuation: CheckedContinuation<URL, any Error>, media: PenHttpMedia) {
            self.continuation = continuation
            self.media = media
        }

        func markCanceled() {
            let cont = lock.withLock { () -> CheckedContinuation<URL, any Error>? in
                canceled = true
                defer { continuation = nil }
                return continuation
            }
            cont?.resume(throwing: CancellationError())
        }

        func onSuccess(resultJson: String) {
            let (cont, wasCanceled) = lock.withLock { () -> (CheckedContinuation<URL, any Error>?, Bool) in
                defer { continuation = nil }
                return (continuation, canceled)
            }
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(resultJson),
                  let rawURL = obj["url"] as? String,
                  let parsed = URL(string: rawURL),
                  let validURL = LiveGoatCoreClient.validatedLoopbackMediaProxyURL(parsed) else {
                cont?.resume(throwing: GoatCoreError.rpcFailure(message: "Malformed Pen media proxy route response."))
                return
            }
            if wasCanceled || cont == nil {
                media.unregisterMediaProxyRoute(routeUrl: validURL.absoluteString)
                return
            }
            cont?.resume(returning: validURL)
        }

        func onFailure(failure: PenHttpFailure) {
            let cont = lock.withLock { () -> CheckedContinuation<URL, any Error>? in
                defer { continuation = nil }
                return continuation
            }
            guard let cont else { return }
            if failure.kind == .canceled {
                cont.resume(throwing: CancellationError())
            } else {
                cont.resume(throwing: GoatCoreError.rpcFailure(message: "Pen media proxy route failed (\(failure.code)): \(failure.message)"))
            }
        }
    }

    private final class PenMediaSinkCompletionBox: PenHttpCompletion, @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<PenHttpSinkResponse, any Error>?

        init(_ continuation: CheckedContinuation<PenHttpSinkResponse, any Error>) {
            self.continuation = continuation
        }

        func onSuccess(resultJson: String) {
            let cont = lock.withLock { () -> CheckedContinuation<PenHttpSinkResponse, any Error>? in
                defer { continuation = nil }
                return continuation
            }
            guard let cont else { return }
            guard let obj = LiveGoatCoreClientProjections.parseJSONObject(resultJson) else {
                cont.resume(throwing: GoatCoreError.rpcFailure(message: "Malformed Pen HTTP fetch response."))
                return
            }
            let status = (obj["status"] as? Int) ?? (obj["status"] as? NSNumber)?.intValue ?? 0
            let contentType = (obj["contentType"] as? String) ?? ""
            let bytesWritten = LiveGoatCoreClientProjections.uint64Value(obj["bytesWritten"]) ?? 0
            cont.resume(returning: PenHttpSinkResponse(status: status, contentType: contentType, bytesWritten: bytesWritten))
        }

        func onFailure(failure: PenHttpFailure) {
            let cont = lock.withLock { () -> CheckedContinuation<PenHttpSinkResponse, any Error>? in
                defer { continuation = nil }
                return continuation
            }
            guard let cont else { return }
            if failure.kind == .canceled {
                cont.resume(throwing: CancellationError())
            } else {
                cont.resume(throwing: GoatCoreError.rpcFailure(message: "Pen HTTP fetch failed (\(failure.code)): \(failure.message)"))
            }
        }
    }

    private func ensureMediaProxyPenHttpMedia() -> PenHttpMedia {
        lock.withLock {
            if let existing = penHttpMediaStorage {
                return existing
            }
            let channel: PenChannel = penChannel == .dev ? .dev : .release
            let config = defaultPenHttpMediaConfig(channel: channel)
            let created: PenHttpMedia
            if let sharedHintCache = handle.penTransport().directHintCache() {
                created = PenHttpMedia.newWithDirectHintCache(config: config, cache: sharedHintCache)
            } else {
                created = PenHttpMedia(config: config)
            }
            penHttpMediaStorage = created
            return created
        }
    }

    private static func baseMediaRequestPayload(_ request: PenHttpRequest) -> [String: Any] {
        [
            "requestId": request.requestID,
            "noiseKey": request.localNoiseKeyB64,
            "nodeId": request.nodeID,
            "noisePub": request.remoteNoisePubB64,
            "relays": request.relays,
            "direct": request.direct,
            "service": request.service,
            "timeoutMs": request.timeoutMs,
            "path": request.path,
        ]
    }

    public func penHttpRegisterMediaProxyRoute(request: PenHttpRequest) async throws -> URL {
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(Self.baseMediaRequestPayload(request))
        let media = ensureMediaProxyPenHttpMedia()
        let stateLock = OSAllocatedUnfairLock<(box: PenMediaProxyRouteCompletionBox?, canceled: Bool)>(
            initialState: (nil, false)
        )

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let completion = PenMediaProxyRouteCompletionBox(continuation, media: media)
                let alreadyCanceled = stateLock.withLock { state -> Bool in
                    state.box = completion
                    return state.canceled
                }
                if alreadyCanceled || Task.isCancelled {
                    completion.markCanceled()
                    return
                }
                media.registerMediaProxyRoute(requestJson: requestJSON, completion: completion)
            }
        } onCancel: {
            let activeBox = stateLock.withLock { state -> PenMediaProxyRouteCompletionBox? in
                state.canceled = true
                return state.box
            }
            activeBox?.markCanceled()
        }
    }

    public func penHttpUnregisterMediaProxyRoute(routeURL: URL) {
        let media = lock.withLock { penHttpMediaStorage }
        media?.unregisterMediaProxyRoute(routeUrl: routeURL.absoluteString)
    }

    public func penHttpFetchToFile(
        request: PenHttpRequest,
        sinkPath: String,
        maxBytes: UInt64
    ) async throws -> PenHttpSinkResponse {
        try await PenHttpConcurrencyLimiter.shared.withPermit {
            var payload = Self.baseMediaRequestPayload(request)
            payload["method"] = request.method
            payload["headers"] = request.headers
            payload["sinkPath"] = sinkPath
            payload["maxBytes"] = maxBytes
            let requestJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
            let media = self.ensureMediaProxyPenHttpMedia()
            let requestID = request.requestID

            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    media.fetchToSink(
                        requestJson: requestJSON,
                        completion: PenMediaSinkCompletionBox(continuation)
                    )
                }
            } onCancel: {
                _ = media.cancel(requestId: requestID)
            }
        }
    }
    #else
    public func penHttpRegisterMediaProxyRoute(request: PenHttpRequest) async throws -> URL {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpRegisterMediaProxyRoute")
    }

    public func penHttpUnregisterMediaProxyRoute(routeURL: URL) {}

    public func penHttpFetchToFile(
        request: PenHttpRequest,
        sinkPath: String,
        maxBytes: UInt64
    ) async throws -> PenHttpSinkResponse {
        throw GoatCoreError.coreBindingNotAttached(operation: "penHttpFetchToFile")
    }
    #endif
}

/// Live Media Studio bindings on `LiveGoatCoreClient`, backed by Noise-authenticated Pen HTTP
/// (`/api/media-gen/*`, matching RN `apps/mobile/src/features/media-gen/api.ts`).
extension LiveGoatCoreClient {
    /// Rust `MAX_HTTP_TIMEOUT_MS` ceiling in `crates/goat2-mobile-transport/src/svc/http_pool.rs:66`.
    static let mediaStudioGenerateTimeoutMs: UInt64 = 300_000

    struct MediaStudioHttpTarget {
        let transportEnvironmentID: String
        let remoteMachineNodeID: String?
        let remoteMachineLabel: String?
    }

    func resolveMediaStudioHttpTarget(environmentId: String) throws -> MediaStudioHttpTarget {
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
        return MediaStudioHttpTarget(transportEnvironmentID: envID, remoteMachineNodeID: nil, remoteMachineLabel: nil)
    }

    private func requireDirectMediaStudioEnvironmentID(environmentId: String) throws -> String {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        if let remoteID = target.remoteMachineNodeID {
            let display = Self.nonEmptyTrimmedMedia(target.remoteMachineLabel) ?? remoteID
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Pair directly with \(display) to use this Media Studio action."))
        }
        return target.transportEnvironmentID
    }

    static func appendingMediaMachineQuery(_ path: String, machineNodeID: String?) -> String {
        guard let machineNodeID = nonEmptyTrimmedMedia(machineNodeID),
              let encoded = encodeMediaURLComponent(machineNodeID) else {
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
        let path = Self.appendingMediaMachineQuery("/api/media-gen/capabilities", machineNodeID: target.remoteMachineNodeID)
        let root = try await performPenHttpJSON(environmentID: target.transportEnvironmentID, method: "GET", path: path)
        return Self.parseMediaCapabilities(root)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        var queryItems = ["limit=\(query.limit)"]
        if let kind = query.kindFilter { queryItems.append("kind=\(kind.rawValue)") }
        if let saved = query.savedOnly { queryItems.append("saved=\(saved ? "true" : "false")") }
        if let cursor = query.cursor, !cursor.isEmpty, let encoded = Self.encodeMediaURLComponent(cursor) {
            queryItems.append("cursor=\(encoded)")
        }
        let path = Self.appendingMediaMachineQuery(
            "/api/media-gen/library?\(queryItems.joined(separator: "&"))",
            machineNodeID: target.remoteMachineNodeID
        )
        let root = try await performPenHttpJSON(environmentID: target.transportEnvironmentID, method: "GET", path: path)
        let items = ((root["items"] as? [[String: Any]]) ?? []).compactMap(Self.parseMediaLibraryItem)
        let nextCursor = (root["nextCursor"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return MediaLibraryPage(items: items, nextCursor: nextCursor, total: (root["total"] as? Int) ?? items.count)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encodedID = Self.encodeMediaURLComponent(itemId) ?? itemId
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
        let encodedID = Self.encodeMediaURLComponent(itemId) ?? itemId
        _ = try await performPenHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/media-gen/library/\(encodedID)/delete"
        )
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        let transportEnvID: String
        let path: String
        let body: [String: Any]
        switch request {
        case .generateImage(let args):
            let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
            transportEnvID = target.transportEnvironmentID
            path = Self.appendingMediaMachineQuery("/api/media-gen/generate-image", machineNodeID: target.remoteMachineNodeID)
            body = Self.buildGenerateBody(
                prompt: args.prompt, model: args.model, provider: args.provider,
                referenceImages: args.referenceImages, aspectRatio: args.aspectRatio, resolution: args.resolution,
                outputPath: args.outputPath, clientRequestId: args.clientRequestId,
                outputFormat: args.outputFormat, transparentBackground: args.transparentBackground
            )
        case .editImage(let args):
            transportEnvID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
            path = "/api/media-gen/edit-image"
            var dict = Self.buildGenerateBody(
                prompt: args.prompt, model: args.model, provider: args.provider,
                referenceImages: args.referenceImages, aspectRatio: args.aspectRatio, resolution: args.resolution,
                outputPath: args.outputPath, clientRequestId: args.clientRequestId,
                outputFormat: args.outputFormat, transparentBackground: args.transparentBackground
            )
            if let mask = args.maskPath { dict["maskPath"] = mask }
            body = dict
        case .generateVideo(let args):
            transportEnvID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
            path = "/api/media-gen/generate-video"
            var dict = Self.buildGenerateBody(
                prompt: args.prompt, model: args.model, provider: args.provider,
                referenceImages: args.referenceImages, aspectRatio: args.aspectRatio, resolution: args.resolution,
                outputPath: args.outputPath, clientRequestId: args.clientRequestId
            )
            if let img = args.imagePath { dict["imagePath"] = img }
            if let dur = args.durationSeconds { dict["durationSeconds"] = dur }
            if let audio = args.audio { dict["audio"] = audio }
            body = dict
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
                ?? GoatL10n.sourceText("Failed to upload media input (HTTP \(resp.status)).")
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
        try await performMediaProviderRequest(
            environmentId: environmentId, provider: provider, method: "PATCH", suffix: "", body: ["enabled": enabled]
        )
    }

    public func saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String
    ) async throws -> MediaCapabilitiesResponse {
        try await performMediaProviderRequest(
            environmentId: environmentId, provider: provider, method: "PUT", suffix: "/key", body: ["apiKey": apiKey]
        )
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await performMediaProviderRequest(
            environmentId: environmentId, provider: provider, method: "POST", suffix: "/key/delete", body: nil
        )
    }

    // MARK: - Helpers & Parsing

    private func performMediaProviderRequest(
        environmentId: String,
        provider: String,
        method: String,
        suffix: String,
        body: [String: Any]?
    ) async throws -> MediaCapabilitiesResponse {
        let envID = try requireDirectMediaStudioEnvironmentID(environmentId: environmentId)
        let encoded = Self.encodeMediaURLComponent(provider) ?? provider
        let root = try await performPenHttpJSON(
            environmentID: envID,
            method: method,
            path: "/api/media-gen/providers/\(encoded)\(suffix)",
            body: body
        )
        return Self.parseMediaCapabilities(root)
    }

    private static func buildGenerateBody(
        prompt: String,
        model: String,
        provider: String?,
        referenceImages: [String],
        aspectRatio: String?,
        resolution: String?,
        outputPath: String?,
        clientRequestId: String?,
        outputFormat: String? = nil,
        transparentBackground: Bool = false
    ) -> [String: Any] {
        var body: [String: Any] = ["prompt": prompt, "model": model]
        if let provider { body["provider"] = provider }
        if !referenceImages.isEmpty { body["referenceImages"] = referenceImages }
        if let aspectRatio { body["aspectRatio"] = aspectRatio }
        if let resolution { body["resolution"] = resolution }
        if let outputFormat { body["outputFormat"] = outputFormat }
        if transparentBackground { body["transparentBackground"] = true }
        if let outputPath { body["outputPath"] = outputPath }
        if let clientRequestId { body["clientRequestId"] = clientRequestId }
        return body
    }

    private static func encodeMediaURLComponent(_ value: String) -> String? {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        return value.addingPercentEncoding(withAllowedCharacters: allowed)
    }

    private static func parseMediaCapabilities(_ root: [String: Any]) -> MediaCapabilitiesResponse {
        let models: [MediaModelCapability] = ((root["models"] as? [[String: Any]]) ?? []).compactMap { m in
            guard let provider = m["provider"] as? String, let modelId = m["modelId"] as? String else { return nil }
            return MediaModelCapability(
                provider: provider,
                modelId: modelId,
                displayName: (m["displayName"] as? String) ?? modelId,
                routeKind: (m["routeKind"] as? String).flatMap(MediaRouteKind.init(rawValue:)),
                configured: (m["configured"] as? Bool) ?? false,
                operations: ((m["operations"] as? [String]) ?? []).compactMap(MediaOperation.init(rawValue:)),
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
        let providers: [MediaProviderStatus] = ((root["providers"] as? [[String: Any]]) ?? []).compactMap { p in
            guard let provider = p["provider"] as? String else { return nil }
            return MediaProviderStatus(
                provider: provider,
                displayName: (p["displayName"] as? String) ?? provider,
                routeKind: (p["routeKind"] as? String).flatMap(MediaRouteKind.init(rawValue:)) ?? .byok,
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
        return MediaLibraryItem(
            id: id,
            kind: (obj["kind"] as? String).flatMap(MediaKind.init(rawValue:)) ?? .image,
            operation: (obj["operation"] as? String).flatMap(MediaOperation.init(rawValue:)) ?? .generateImage,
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
