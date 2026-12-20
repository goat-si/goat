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
                return
            }
            cont.resume(throwing: GoatCoreError.rpcFailure(message: "Pen media proxy route failed (\(failure.code)): \(failure.message)"))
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
                return
            }
            cont.resume(throwing: GoatCoreError.rpcFailure(message: "Pen HTTP fetch failed (\(failure.code)): \(failure.message)"))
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
            if let path = Self.directHintCachePath(channel: channel),
               let hintCache = try? penDirectHintCacheOpen(path: path, channel: channel) {
                created = PenHttpMedia.newWithDirectHintCache(config: config, cache: hintCache)
            } else {
                created = PenHttpMedia(config: config)
            }
            penHttpMediaStorage = created
            return created
        }
    }

    public func penHttpRegisterMediaProxyRoute(request: PenHttpRequest) async throws -> URL {
        let payload: [String: Any] = [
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
        let requestJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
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
            let payload: [String: Any] = [
                "requestId": request.requestID,
                "noiseKey": request.localNoiseKeyB64,
                "nodeId": request.nodeID,
                "noisePub": request.remoteNoisePubB64,
                "relays": request.relays,
                "direct": request.direct,
                "service": request.service,
                "timeoutMs": request.timeoutMs,
                "method": request.method,
                "path": request.path,
                "headers": request.headers,
                "sinkPath": sinkPath,
                "maxBytes": maxBytes,
            ]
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

/// Bounded per-client tracker for registered Rust `PenHttpMedia` loopback proxy routes
/// (matches Rust `MAX_PROXY_ROUTES = 64`), handling explicit unregistration, key-rotation cleanup,
/// environment-purge generation fencing, and deallocated-client sweeps without fighting Rust's
/// access-time LRU eviction of actively playing `AVPlayer` streams.
final class PenMediaProxyRouteRegistry: @unchecked Sendable {
    static let shared = PenMediaProxyRouteRegistry()
    static let maxRoutesPerClient = 64

    private struct RouteKey: Hashable {
        let environmentID: String
        let requestPath: String
    }

    private struct TrackedRoute {
        let key: RouteKey
        let url: URL
        var lastUsedTick: UInt64
    }

    private struct ClientBucket {
        weak var client: LiveGoatCoreClient?
        weak var bridge: (any PenMediaProxyBridgeProtocol)?
        var routesByKey: [RouteKey: TrackedRoute] = [:]
        var envPurgeGeneration: [String: UInt64] = [:]
    }

    private let lock = NSLock()
    private var tick: UInt64 = 0
    private var buckets: [ObjectIdentifier: ClientBucket] = [:]

    func currentEnvironmentGeneration(client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock {
            buckets[clientID]?.envPurgeGeneration[environmentID] ?? 0
        }
    }

    /// Records a newly registered route if `environmentID` was not purged while registration was in flight.
    /// Returns `false` when fenced by a concurrent purge (caller must immediately unregister `url`).
    func record(
        client: LiveGoatCoreClient,
        bridge: any PenMediaProxyBridgeProtocol,
        environmentID: String,
        requestPath: String,
        url: URL,
        expectedEnvGeneration: UInt64
    ) -> Bool {
        let clientID = ObjectIdentifier(client)
        let key = RouteKey(environmentID: environmentID, requestPath: requestPath)
        let (accepted, toUnregister): (Bool, [(any PenMediaProxyBridgeProtocol, URL)]) = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var bucket = buckets[clientID] ?? ClientBucket(client: client, bridge: bridge)
            bucket.client = client
            bucket.bridge = bridge

            let currentGen = bucket.envPurgeGeneration[environmentID] ?? 0
            guard currentGen == expectedEnvGeneration else {
                buckets[clientID] = bucket
                return (false, stale)
            }

            tick &+= 1
            let replacedURL = bucket.routesByKey[key]?.url
            bucket.routesByKey[key] = TrackedRoute(key: key, url: url, lastUsedTick: tick)

            // Cap metadata map size without calling `unregisterMediaProxyRoute`: Rust `MediaProxy`
            // owns true access-time LRU eviction on HTTP Range traffic so active playback is never killed.
            while bucket.routesByKey.count > Self.maxRoutesPerClient {
                guard let oldest = bucket.routesByKey.values.min(by: { $0.lastUsedTick < $1.lastUsedTick }) else {
                    break
                }
                bucket.routesByKey.removeValue(forKey: oldest.key)
            }
            buckets[clientID] = bucket

            if let replacedURL, replacedURL != url, !isURLReferencedLocked(replacedURL, onBridge: bridge) {
                stale.append((bridge, replacedURL))
            }
            return (true, stale)
        }
        for (targetBridge, staleURL) in toUnregister {
            targetBridge.penHttpUnregisterMediaProxyRoute(routeURL: staleURL)
        }
        return accepted
    }

    func unregister(client: LiveGoatCoreClient, routeURL: URL, bridge: (any PenMediaProxyBridgeProtocol)?) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var resolvedBridge = bridge
            if var bucket = buckets[clientID] {
                resolvedBridge = resolvedBridge ?? bucket.bridge
                let matchingKeys = bucket.routesByKey.compactMap { $0.value.url == routeURL ? $0.key : nil }
                for key in matchingKeys {
                    bucket.routesByKey.removeValue(forKey: key)
                }
                if bucket.routesByKey.isEmpty && bucket.envPurgeGeneration.isEmpty {
                    buckets.removeValue(forKey: clientID)
                } else {
                    buckets[clientID] = bucket
                }
            }
            if let resolvedBridge, !isURLReferencedLocked(routeURL, onBridge: resolvedBridge) {
                stale.append((resolvedBridge, routeURL))
            }
            return stale
        }
        for (targetBridge, targetURL) in toUnregister {
            targetBridge.penHttpUnregisterMediaProxyRoute(routeURL: targetURL)
        }
    }

    func unregisterEnvironment(client: LiveGoatCoreClient, environmentID: String, bridge: (any PenMediaProxyBridgeProtocol)?) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var bucket = buckets[clientID] ?? ClientBucket(client: client, bridge: bridge)
            bucket.client = client
            bucket.bridge = bridge ?? bucket.bridge
            bucket.envPurgeGeneration[environmentID, default: 0] &+= 1
            let matching = bucket.routesByKey.values
                .filter { $0.key.environmentID == environmentID }
                .sorted { $0.lastUsedTick < $1.lastUsedTick }
            for entry in matching {
                bucket.routesByKey.removeValue(forKey: entry.key)
            }
            buckets[clientID] = bucket

            if let activeBridge = bucket.bridge {
                var seen: Set<URL> = []
                for entry in matching where seen.insert(entry.url).inserted {
                    if !isURLReferencedLocked(entry.url, onBridge: activeBridge) {
                        stale.append((activeBridge, entry.url))
                    }
                }
            }
            return stale
        }
        for (targetBridge, targetURL) in toUnregister {
            targetBridge.penHttpUnregisterMediaProxyRoute(routeURL: targetURL)
        }
    }

    func unregisterAll(client: LiveGoatCoreClient, bridge: (any PenMediaProxyBridgeProtocol)?) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            if let bucket = buckets.removeValue(forKey: clientID) {
                let ordered = bucket.routesByKey.values.sorted { $0.lastUsedTick < $1.lastUsedTick }
                if let activeBridge = bridge ?? bucket.bridge {
                    var seen: Set<URL> = []
                    for entry in ordered where seen.insert(entry.url).inserted {
                        if !isURLReferencedLocked(entry.url, onBridge: activeBridge) {
                            stale.append((activeBridge, entry.url))
                        }
                    }
                }
            }
            return stale
        }
        for (targetBridge, targetURL) in toUnregister {
            targetBridge.penHttpUnregisterMediaProxyRoute(routeURL: targetURL)
        }
    }

    private func isURLReferencedLocked(_ url: URL, onBridge bridge: any PenMediaProxyBridgeProtocol) -> Bool {
        let targetBridgeID = ObjectIdentifier(bridge)
        for bucket in buckets.values {
            guard let bucketBridge = bucket.bridge, ObjectIdentifier(bucketBridge) == targetBridgeID else {
                continue
            }
            if bucket.routesByKey.values.contains(where: { $0.url == url }) {
                return true
            }
        }
        return false
    }

    private func sweepDeadClientsLocked() -> [(any PenMediaProxyBridgeProtocol, URL)] {
        var stale: [(any PenMediaProxyBridgeProtocol, URL)] = []
        let deadKeys = buckets.compactMap { $0.value.client == nil ? $0.key : nil }
        var deadBuckets: [ClientBucket] = []
        for deadKey in deadKeys {
            if let bucket = buckets.removeValue(forKey: deadKey) {
                deadBuckets.append(bucket)
            }
        }
        for bucket in deadBuckets {
            guard let activeBridge = bucket.bridge else { continue }
            var seen: Set<URL> = []
            for entry in bucket.routesByKey.values where seen.insert(entry.url).inserted {
                if !isURLReferencedLocked(entry.url, onBridge: activeBridge) {
                    stale.append((activeBridge, entry.url))
                }
            }
        }
        return stale
    }
}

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

    static func validatedLoopbackMediaProxyURL(_ url: URL) -> URL? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == "http",
              components.host == "127.0.0.1",
              let port = components.port, port > 0,
              components.user == nil,
              components.password == nil,
              !components.path.isEmpty,
              components.path.hasPrefix("/") else {
            return nil
        }
        return url
    }

    func registerManagedMediaProxyRoute(
        using proxyBridge: any PenMediaProxyBridgeProtocol,
        environmentID: String,
        request: PenHttpRequest
    ) async throws -> URL {
        let envGen = PenMediaProxyRouteRegistry.shared.currentEnvironmentGeneration(
            client: self,
            environmentID: environmentID
        )
        let rawURL = try await proxyBridge.penHttpRegisterMediaProxyRoute(request: request)
        guard let validURL = Self.validatedLoopbackMediaProxyURL(rawURL) else {
            proxyBridge.penHttpUnregisterMediaProxyRoute(routeURL: rawURL)
            throw GoatCoreError.rpcFailure(message: "Rejected non-loopback Pen media proxy URL.")
        }
        let recorded = PenMediaProxyRouteRegistry.shared.record(
            client: self,
            bridge: proxyBridge,
            environmentID: environmentID,
            requestPath: request.path,
            url: validURL,
            expectedEnvGeneration: envGen
        )
        guard recorded else {
            proxyBridge.penHttpUnregisterMediaProxyRoute(routeURL: validURL)
            throw CancellationError()
        }
        return validURL
    }

    /// Unregisters a previously registered Range 206 loopback proxy route via Rust `PenHttpMedia`.
    public func unregisterMediaProxyRoute(_ routeURL: URL) {
        PenMediaProxyRouteRegistry.shared.unregister(
            client: self,
            routeURL: routeURL,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
    }

    /// Unregisters all Range 206 proxy routes and purges Rust `PenMediaDiskCache` entries for `environmentID`.
    public func unregisterMediaProxyRoutes(environmentID: String) {
        PenMediaProxyRouteRegistry.shared.unregisterEnvironment(
            client: self,
            environmentID: environmentID,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
        GoatImageCache.shared.purgeEnvironment(environmentID)
    }

    /// Unregisters all Range 206 proxy routes owned by this client.
    public func unregisterAllMediaProxyRoutes() {
        PenMediaProxyRouteRegistry.shared.unregisterAll(
            client: self,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
    }

    /// Fetches a Pen HTTP media resource into Rust `PenMediaDiskCache` using atomic `.part` publish
    /// (streaming directly to disk when `PenMediaProxyBridgeProtocol` is available, never keeping
    /// a local Swift disk-cache eviction manager).
    func fetchPenMediaIntoDiskCache(
        environmentID: String,
        request: PenHttpRequest,
        preferredKind: GoatMediaCacheKind?,
        maxBytes: UInt64,
        fallbackContentType: String,
        imageCache: GoatImageCache
    ) async throws -> GoatMediaDiskCacheEntry {
        let lookupKinds: [GoatMediaCacheKind] = preferredKind.map { [$0] } ?? [.video, .image]
        for candidateKind in lookupKinds {
            if let hit = imageCache.lookupDiskEntry(
                environmentID: environmentID,
                path: request.path,
                kind: candidateKind
            ) {
                return hit
            }
        }
        let initialKind = preferredKind ?? .image
        guard let reservation = try imageCache.prepareDiskPart(
            environmentID: environmentID,
            path: request.path,
            kind: initialKind
        ) else {
            throw GoatCoreError.rpcFailure(message: "Pen media disk cache unavailable.")
        }
        var activePartPaths = [reservation.partPath]
        do {
            let contentType = try await downloadPenHttpRequestToPart(
                request: request,
                partPath: reservation.partPath,
                maxBytes: maxBytes,
                fallbackContentType: fallbackContentType
            )
            let publishKind = preferredKind ?? Self.inferredMediaCacheKind(path: request.path, mimeType: contentType) ?? .image
            let publishPartPath: String
            if publishKind != initialKind,
               let matchingReservation = try imageCache.prepareDiskPart(
                   environmentID: environmentID,
                   path: request.path,
                   kind: publishKind
               ) {
                activePartPaths.append(matchingReservation.partPath)
                try FileManager.default.moveItem(
                    at: URL(fileURLWithPath: reservation.partPath),
                    to: URL(fileURLWithPath: matchingReservation.partPath)
                )
                publishPartPath = matchingReservation.partPath
            } else {
                publishPartPath = reservation.partPath
            }
            guard let published = try imageCache.publishDiskPart(
                environmentID: environmentID,
                path: request.path,
                kind: publishKind,
                partPath: publishPartPath,
                contentType: contentType
            ) else {
                throw GoatCoreError.rpcFailure(message: "Failed to publish Pen media disk cache entry.")
            }
            return published
        } catch {
            for partPath in activePartPaths {
                _ = imageCache.abortDiskPart(partPath: partPath)
            }
            throw error
        }
    }

    private func downloadPenHttpRequestToPart(
        request: PenHttpRequest,
        partPath: String,
        maxBytes: UInt64,
        fallbackContentType: String
    ) async throws -> String {
        if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            let sinkResp = try await proxyBridge.penHttpFetchToFile(
                request: request,
                sinkPath: partPath,
                maxBytes: maxBytes
            )
            guard (200..<300).contains(sinkResp.status) else {
                throw GoatCoreError.rpcFailure(message: "Could not download media file (HTTP \(sinkResp.status)).")
            }
            return Self.nonEmptyTrimmed(sinkResp.contentType) ?? fallbackContentType
        }
        let binary = try await bridge.penHttpFetchData(request: request, maxBytes: maxBytes)
        guard (200..<300).contains(binary.status) else {
            throw GoatCoreError.rpcFailure(message: "Could not download media file (HTTP \(binary.status)).")
        }
        try binary.data.write(to: URL(fileURLWithPath: partPath))
        return Self.nonEmptyTrimmed(binary.contentType) ?? fallbackContentType
    }

    private static func isThumbnailOrRasterImagePath(_ normalizedPath: String) -> Bool {
        if let comps = URLComponents(string: normalizedPath),
           comps.queryItems?.contains(where: { $0.name == "thumb" && $0.value != "0" }) == true {
            return true
        }
        let pathOnly = URLComponents(string: normalizedPath)?.path ?? normalizedPath
        let ext = (pathOnly as NSString).pathExtension.lowercased()
        return ["avif", "bmp", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "tif", "tiff", "webp"].contains(ext)
    }

    private static func inferredMediaCacheKind(path: String, mimeType: String?) -> GoatMediaCacheKind? {
        if let normalizedMime = nonEmptyTrimmed(mimeType)?.lowercased() {
            if normalizedMime.hasPrefix("video/") || normalizedMime.hasPrefix("audio/") {
                return .video
            }
            if normalizedMime.hasPrefix("image/") {
                return .image
            }
        }
        let pathOnly = URLComponents(string: path)?.path ?? path
        let ext = (pathOnly as NSString).pathExtension.lowercased()
        if ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm", "mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "weba"].contains(ext) {
            return .video
        }
        if isThumbnailOrRasterImagePath(path) {
            return .image
        }
        return nil
    }

    private static func makeShareExportURL(fileName: String) throws -> URL {
        let exportDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-media-share", isDirectory: true)
        try FileManager.default.createDirectory(at: exportDir, withIntermediateDirectories: true)
        return exportDir.appendingPathComponent("\(UUID().uuidString)-\(fileName)")
    }

    private static func materializeShareExportURL(fromCachedPath cachedPath: String, fileName: String) throws -> URL {
        let dest = try makeShareExportURL(fileName: fileName)
        // APFS CoW copy avoids extra storage blocks while isolating the cached inode from mutations.
        try FileManager.default.copyItem(at: URL(fileURLWithPath: cachedPath), to: dest)
        return dest
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await resolveMediaFileURL(environmentId: environmentId, path: path, imageCache: .shared)
    }

    func resolveMediaFileURL(
        environmentId: String,
        path: String,
        imageCache: GoatImageCache
    ) async throws -> URL {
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
        // RS-4: Populate and serve thumbnails/raster images via Rust `PenMediaDiskCache` so
        // repeated launches hit L2 disk cache without opening unpooled proxy sessions or
        // consuming `MediaProxy` route slots needed by active videos.
        if Self.isThumbnailOrRasterImagePath(normalizedPath), imageCache.diskCache != nil {
            let entry = try await fetchPenMediaIntoDiskCache(
                environmentID: target.transportEnvironmentID,
                request: req,
                preferredKind: .image,
                maxBytes: GoatMediaDiskCacheConfig.defaultMaxImageBytes,
                fallbackContentType: "application/octet-stream",
                imageCache: imageCache
            )
            return URL(fileURLWithPath: entry.filePath)
        }
        // PAR-03: Register Range 206 loopback proxy route via Rust PenHttpMedia so AVPlayer streams
        // and seeks large videos over Pen HTTP without full-blob buffering or OOM.
        if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            return try await registerManagedMediaProxyRoute(
                using: proxyBridge,
                environmentID: target.transportEnvironmentID,
                request: req
            )
        }
        let downloaded = try await downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: nil,
            mimeType: nil,
            imageCache: imageCache
        )
        return downloaded.localFileURL
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType,
            imageCache: .shared
        )
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?,
        imageCache: GoatImageCache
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

        if let diskCache = imageCache.diskCache {
            let preferredKind = Self.inferredMediaCacheKind(path: normalizedPath, mimeType: mimeType)
            let lookupKinds: [GoatMediaCacheKind] = preferredKind.map { [$0] } ?? [.video, .image]
            for candidateKind in lookupKinds {
                if let hit = imageCache.lookupDiskEntry(
                    environmentID: target.transportEnvironmentID,
                    path: requestPath,
                    kind: candidateKind
                ) {
                    let effectiveMime = Self.nonEmptyTrimmed(mimeType) ?? Self.nonEmptyTrimmed(hit.contentType)
                    let resolvedName = Self.resolveDownloadedMediaFileName(
                        fileName: fileName,
                        requestPath: normalizedPath,
                        mimeType: effectiveMime
                    )
                    let exportURL = try Self.materializeShareExportURL(fromCachedPath: hit.filePath, fileName: resolvedName)
                    return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                }
            }

            let initialKind = preferredKind ?? .image
            if let reservation = try imageCache.prepareDiskPart(
                environmentID: target.transportEnvironmentID,
                path: requestPath,
                kind: initialKind
            ) {
                var activePartPaths = [reservation.partPath]
                do {
                    let downloadedContentType = try await downloadPenHttpRequestToPart(
                        request: req,
                        partPath: reservation.partPath,
                        maxBytes: 100 * 1024 * 1024,
                        fallbackContentType: Self.nonEmptyTrimmed(mimeType) ?? "application/octet-stream"
                    )
                    let effectiveMime = Self.nonEmptyTrimmed(mimeType) ?? Self.nonEmptyTrimmed(downloadedContentType)
                    let resolvedName = Self.resolveDownloadedMediaFileName(
                        fileName: fileName,
                        requestPath: normalizedPath,
                        mimeType: effectiveMime
                    )
                    let publishKind = preferredKind ?? Self.inferredMediaCacheKind(path: normalizedPath, mimeType: effectiveMime) ?? .image
                    let fileSize = UInt64(
                        max(0, (try? FileManager.default.attributesOfItem(atPath: reservation.partPath)[.size] as? NSNumber)?.int64Value ?? 0)
                    )
                    let cacheCfg = diskCache.config()
                    let bucketMaxBytes = publishKind == .video ? cacheCfg.maxVideoBytes : cacheCfg.maxImageBytes

                    // Oversized share exports (> 48 MiB image / > 96 MiB video) bypass the bounded
                    // cache without failing or re-downloading by moving the `.part` directly to export.
                    if fileSize > bucketMaxBytes {
                        let exportURL = try Self.makeShareExportURL(fileName: resolvedName)
                        try FileManager.default.moveItem(at: URL(fileURLWithPath: reservation.partPath), to: exportURL)
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }

                    let publishPartPath: String
                    if publishKind != initialKind,
                       let matchingReservation = try imageCache.prepareDiskPart(
                           environmentID: target.transportEnvironmentID,
                           path: requestPath,
                           kind: publishKind
                       ) {
                        activePartPaths.append(matchingReservation.partPath)
                        try FileManager.default.moveItem(
                            at: URL(fileURLWithPath: reservation.partPath),
                            to: URL(fileURLWithPath: matchingReservation.partPath)
                        )
                        publishPartPath = matchingReservation.partPath
                    } else {
                        publishPartPath = reservation.partPath
                    }

                    if let published = try? imageCache.publishDiskPart(
                        environmentID: target.transportEnvironmentID,
                        path: requestPath,
                        kind: publishKind,
                        partPath: publishPartPath,
                        contentType: downloadedContentType
                    ) {
                        let exportURL = try Self.materializeShareExportURL(fromCachedPath: published.filePath, fileName: resolvedName)
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }

                    // If publish failed for a cache-level reason while the `.part` file is intact, move directly to export.
                    if FileManager.default.fileExists(atPath: publishPartPath) {
                        let exportURL = try Self.makeShareExportURL(fileName: resolvedName)
                        try FileManager.default.moveItem(at: URL(fileURLWithPath: publishPartPath), to: exportURL)
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }
                    throw GoatCoreError.rpcFailure(message: "Failed to persist downloaded media file.")
                } catch {
                    for partPath in activePartPaths {
                        _ = imageCache.abortDiskPart(partPath: partPath)
                    }
                    throw error
                }
            }
        }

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
        let dest = try Self.makeShareExportURL(fileName: resolvedName)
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
