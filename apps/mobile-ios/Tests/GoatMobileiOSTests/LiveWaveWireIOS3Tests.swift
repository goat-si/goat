import CoreGraphics
import Foundation
import ImageIO
import os
import XCTest
@testable import GoatMobileiOSCore

// MARK: - In-Memory Test Double for Rust PenMediaDiskCache (RS-4)

private final class FakeMediaDiskCacheBackend: GoatMediaDiskCacheBackend, @unchecked Sendable {
    enum FailureMode: Error {
        case simulatedIO
        case tooLarge
    }

    private let lock = NSLock()
    private let rootDir: URL
    private let cfg: GoatMediaDiskCacheConfig
    private var entriesByKey: [String: GoatMediaDiskCacheEntry] = [:]

    private(set) var cacheKeyCalls = 0
    private(set) var preparePartCalls = 0
    private(set) var publishPartCalls = 0
    private(set) var lookupCalls = 0
    private(set) var abortPartPaths: [String] = []
    private(set) var purgedEnvironmentIDs: [String] = []
    private(set) var pruneCalls = 0
    private(set) var clearCalls = 0
    var failNextPublishWith: FailureMode?

    init(
        rootDir: URL,
        maxImages: UInt32 = 100,
        maxImageBytes: UInt64 = 48 * 1024 * 1024,
        maxVideos: UInt32 = 12,
        maxVideoBytes: UInt64 = 96 * 1024 * 1024,
        ttlMs: UInt64 = GoatMediaDiskCacheConfig.defaultTTLMs
    ) throws {
        self.rootDir = rootDir
        try FileManager.default.createDirectory(at: rootDir, withIntermediateDirectories: true)
        self.cfg = GoatMediaDiskCacheConfig(
            mediaCacheDir: rootDir.path,
            maxImages: maxImages,
            maxImageBytes: maxImageBytes,
            maxVideos: maxVideos,
            maxVideoBytes: maxVideoBytes,
            ttlMs: ttlMs
        )
    }

    func config() -> GoatMediaDiskCacheConfig { cfg }

    func cacheKey(environmentID: String, path: String, kind: GoatMediaCacheKind) throws -> String {
        lock.withLock {
            cacheKeyCalls += 1
            return Self.deriveKey(environmentID: environmentID, path: path, kind: kind)
        }
    }

    func preparePartPath(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind
    ) throws -> GoatMediaDiskCacheReservation {
        lock.withLock {
            preparePartCalls += 1
            let key = Self.deriveKey(environmentID: environmentID, path: path, kind: kind)
            let part = rootDir.appendingPathComponent("\(key).\(UUID().uuidString).part").path
            let final = rootDir.appendingPathComponent("\(key).bin").path
            return GoatMediaDiskCacheReservation(cacheKey: key, partPath: part, finalPath: final)
        }
    }

    func publishPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry {
        try lock.withLock {
            publishPartCalls += 1
            if let failure = failNextPublishWith {
                failNextPublishWith = nil
                throw failure
            }
            let key = Self.deriveKey(environmentID: environmentID, path: path, kind: kind)
            let partFileName = URL(fileURLWithPath: partPath).lastPathComponent
            guard partFileName.hasPrefix("\(key).") && partFileName.hasSuffix(".part") else {
                throw FailureMode.simulatedIO
            }
            let data = try Data(contentsOf: URL(fileURLWithPath: partPath))
            guard !data.isEmpty else { throw FailureMode.simulatedIO }
            let finalURL = rootDir.appendingPathComponent("\(key).bin")
            try? FileManager.default.removeItem(at: finalURL)
            try FileManager.default.moveItem(at: URL(fileURLWithPath: partPath), to: finalURL)
            let entry = GoatMediaDiskCacheEntry(
                cacheKey: key,
                environmentID: environmentID,
                path: path,
                kind: kind,
                filePath: finalURL.path,
                contentType: contentType,
                sizeBytes: UInt64(data.count),
                createdAtMs: nowMs,
                lastAccessedAtMs: nowMs,
                expiresAtMs: nowMs + Int64(cfg.ttlMs)
            )
            entriesByKey[key] = entry
            return entry
        }
    }

    func lookup(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry? {
        lock.withLock {
            lookupCalls += 1
            let key = Self.deriveKey(environmentID: environmentID, path: path, kind: kind)
            guard let entry = entriesByKey[key] else { return nil }
            if entry.expiresAtMs <= nowMs || !FileManager.default.fileExists(atPath: entry.filePath) {
                entriesByKey.removeValue(forKey: key)
                try? FileManager.default.removeItem(atPath: entry.filePath)
                return nil
            }
            return entry
        }
    }

    func abortPart(partPath: String) -> Bool {
        lock.withLock {
            abortPartPaths.append(partPath)
            guard FileManager.default.fileExists(atPath: partPath) else { return false }
            do {
                try FileManager.default.removeItem(atPath: partPath)
                return true
            } catch {
                return false
            }
        }
    }

    func purgeEnvironment(environmentID: String) throws -> UInt32 {
        lock.withLock {
            purgedEnvironmentIDs.append(environmentID)
            let matching = entriesByKey.filter { $0.value.environmentID == environmentID }
            for (key, entry) in matching {
                try? FileManager.default.removeItem(atPath: entry.filePath)
                entriesByKey.removeValue(forKey: key)
            }
            return UInt32(matching.count)
        }
    }

    func prune(nowMs: Int64) throws -> GoatMediaDiskCacheStats {
        lock.withLock {
            pruneCalls += 1
            let expired = entriesByKey.filter { $0.value.expiresAtMs <= nowMs }
            for (key, entry) in expired {
                try? FileManager.default.removeItem(atPath: entry.filePath)
                entriesByKey.removeValue(forKey: key)
            }
            return computeStatsLocked(evicted: UInt32(expired.count))
        }
    }

    func stats(nowMs: Int64) throws -> GoatMediaDiskCacheStats {
        lock.withLock { computeStatsLocked(evicted: 0) }
    }

    func clear() throws -> UInt32 {
        lock.withLock {
            clearCalls += 1
            let count = UInt32(entriesByKey.count)
            for entry in entriesByKey.values {
                try? FileManager.default.removeItem(atPath: entry.filePath)
            }
            entriesByKey.removeAll()
            return count
        }
    }

    private func computeStatsLocked(evicted: UInt32) -> GoatMediaDiskCacheStats {
        var imgCount: UInt32 = 0
        var imgBytes: UInt64 = 0
        var vidCount: UInt32 = 0
        var vidBytes: UInt64 = 0
        for entry in entriesByKey.values {
            switch entry.kind {
            case .image:
                imgCount += 1
                imgBytes += entry.sizeBytes
            case .video:
                vidCount += 1
                vidBytes += entry.sizeBytes
            }
        }
        return GoatMediaDiskCacheStats(
            imageCount: imgCount,
            imageBytes: imgBytes,
            videoCount: vidCount,
            videoBytes: vidBytes,
            evictedEntries: evicted
        )
    }

    private static func deriveKey(environmentID: String, path: String, kind: GoatMediaCacheKind) -> String {
        let raw = "\(kind.rawValue)|\(environmentID)|\(path)"
        return raw.utf8.map { String(format: "%02x", $0) }.joined().prefix(64).description
    }
}

// MARK: - Test Double Conforming to NativeClientBridgeProtocol + PenMediaProxyBridgeProtocol

private final class FakeMediaProxyNativeClientBridge: NativeClientBridgeProtocol, PenMediaProxyBridgeProtocol, @unchecked Sendable {
    private let inner = FakeNativeClientBridge()
    private let lock = NSLock()
    private var nextRouteCounter = 0

    private(set) var registeredProxyRequests: [PenHttpRequest] = []
    private(set) var unregisteredProxyURLs: [URL] = []
    private(set) var fetchToFileCalls: [(request: PenHttpRequest, sinkPath: String, maxBytes: UInt64)] = []

    var registerProxyHandler: (@Sendable (PenHttpRequest) async throws -> URL)?
    var fetchToFileHandler: (@Sendable (PenHttpRequest, String, UInt64) async throws -> PenHttpSinkResponse)?

    var openedSockets: [PenOpenSocketRequest] { inner.openedSockets }
    var recordedPenHttpFetches: [PenHttpRequest] { inner.recordedPenHttpFetches }
    var recordedRPCs: [FakeNativeClientBridge.RecordedRPC] { inner.recordedRPCs }
    var rpcResponder: (@Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?))? {
        get { inner.rpcResponder }
        set { inner.rpcResponder = newValue }
    }
    var penHttpFetchHandler: (@Sendable (_ request: PenHttpRequest, _ maxBytes: UInt64) throws -> PenHttpBinaryResponse)? {
        get { inner.penHttpFetchHandler }
        set { inner.penHttpFetchHandler = newValue }
    }

    func emitInboundFrame(environmentID: String, socketID: String, rawJSON: String) {
        inner.emitInboundFrame(environmentID: environmentID, socketID: socketID, rawJSON: rawJSON)
    }

    // MARK: PenMediaProxyBridgeProtocol

    func penHttpRegisterMediaProxyRoute(request: PenHttpRequest) async throws -> URL {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest) async throws -> URL)? in
            registeredProxyRequests.append(request)
            return registerProxyHandler
        }
        if let handler {
            return try await handler(request)
        }
        let seq = lock.withLock { () -> Int in
            nextRouteCounter += 1
            return nextRouteCounter
        }
        let pathOnly = URLComponents(string: request.path)?.path ?? request.path
        let leaf = URL(fileURLWithPath: pathOnly).lastPathComponent
        let fileName = leaf.isEmpty || leaf == "/" ? "media" : leaf
        return URL(string: "http://127.0.0.1:49152/m/tok123/route-\(seq)/\(fileName)")!
    }

    func penHttpUnregisterMediaProxyRoute(routeURL: URL) {
        lock.withLock {
            unregisteredProxyURLs.append(routeURL)
        }
    }

    func penHttpFetchToFile(
        request: PenHttpRequest,
        sinkPath: String,
        maxBytes: UInt64
    ) async throws -> PenHttpSinkResponse {
        let handler = lock.withLock { () -> (@Sendable (PenHttpRequest, String, UInt64) async throws -> PenHttpSinkResponse)? in
            fetchToFileCalls.append((request, sinkPath, maxBytes))
            return fetchToFileHandler
        }
        if let handler {
            return try await handler(request, sinkPath, maxBytes)
        }
        let payload = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        try payload.write(to: URL(fileURLWithPath: sinkPath), options: .atomic)
        return PenHttpSinkResponse(status: 200, contentType: "image/png", bytesWritten: UInt64(payload.count))
    }

    // MARK: Forwarding NativeClientBridgeProtocol

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
    func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
        try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
    }
    func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
    func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
        try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
    func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
    var publishesPendingOutboxChanges: Bool { inner.publishesPendingOutboxChanges }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func compiledRelays() -> [String] { inner.compiledRelays() }
    func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
    func penHttpUpload(request: PenHttpUploadRequest, progress: @escaping @Sendable (UInt64, UInt64) -> Void) async throws -> PenHttpUploadResponse {
        try await inner.penHttpUpload(request: request, progress: progress)
    }
    func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse { try await inner.penHttpRequest(request: request) }
    func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse { try await inner.penHttpUploadBytes(request: request, body: body) }
    func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse { try await inner.penHttpFetchData(request: request, maxBytes: maxBytes) }
    func registerPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: UInt64) throws {
        try inner.registerPushDevice(noiseKeyB64: noiseKeyB64, baseUrl: baseUrl, accountId: accountId, deviceId: deviceId, platform: platform, pushToken: pushToken, environment: environment, entitlement: entitlement, timeoutMs: timeoutMs)
    }
    func unregisterPushDevice(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String, timeoutMs: UInt64) throws {
        try inner.unregisterPushDevice(noiseKeyB64: noiseKeyB64, baseUrl: baseUrl, accountId: accountId, deviceId: deviceId, entitlement: entitlement, timeoutMs: timeoutMs)
    }
}

// MARK: - Wave-Wire-iOS-3 Verification Suite (RS-4 + PAR-03)

final class LiveWaveWireIOS3Tests: XCTestCase {
    private static let hubEnvID = "11111111-2222-4333-8444-555555555555"
    private static let hubPenNodeID = "pennodehub0000000000000001"
    private static let peerNodeID = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"

    private static func makePNGData(width: Int, height: Int, red: CGFloat, green: CGFloat, blue: CGFloat) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw NSError(domain: "LiveWaveWireIOS3Tests", code: 1)
        }
        context.setFillColor(red: red, green: green, blue: blue, alpha: 1.0)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let cgImage = context.makeImage() else {
            throw NSError(domain: "LiveWaveWireIOS3Tests", code: 2)
        }
        let mutableData = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(mutableData, "public.png" as CFString, 1, nil) else {
            throw NSError(domain: "LiveWaveWireIOS3Tests", code: 3)
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        guard CGImageDestinationFinalize(dest) else {
            throw NSError(domain: "LiveWaveWireIOS3Tests", code: 4)
        }
        return mutableData as Data
    }

    private static func makeConnectedProxyHubClient() async throws -> (
        client: LiveGoatCoreClient,
        bridge: FakeMediaProxyNativeClientBridge,
        socketID: String
    ) {
        let bridge = FakeMediaProxyNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubPenNodeID,
                displayName: "Hub Mac",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["wss://relay.example.invalid"],
                direct: ["100.64.0.10:47021"],
                hostAddress: "100.64.0.10:47021",
                routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        client.drainQueue.sync {}
        let socketID = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: #"{"type":"phone_hello","environmentId":"11111111-2222-4333-8444-555555555555","label":"Hub Mac","phoneId":"phone-owner-1","trustLevel":"owner","scopes":["filesystem:read","filesystem:write","settings:write"]}"#
        )
        client.drainQueue.sync {}
        return (client, bridge, socketID)
    }

    // MARK: - RS-4: GoatImageCache Delegates Disk Persistence, Atomic .part, TTL & Purge to PenMediaDiskCache

    func testRS4GoatImageCacheDelegatesDiskPublishLookupAbortTTLPurgePruneClear() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave-wire-ios3-disk-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let backend = try FakeMediaDiskCacheBackend(rootDir: tempDir, ttlMs: 1_000)
        let cache = GoatImageCache(countLimit: 16, totalCostLimit: 8 * 1024 * 1024, diskCache: backend)
        let png = try Self.makePNGData(width: 64, height: 64, red: 0.2, green: 0.6, blue: 0.8)
        let t0: Int64 = 1_700_000_000_000

        // 1. Cold miss reserves .part, fetches, publishes atomically, and decodes off main thread.
        let fetchCalls = OSAllocatedUnfairLock(initialState: 0)
        let first = await cache.loadPenImage(
            environmentID: "env-a",
            path: "/api/assets/avatar.png",
            maxPixelDimension: 64,
            nowMs: t0
        ) { partPath in
            fetchCalls.withLock { $0 += 1 }
            try png.write(to: URL(fileURLWithPath: partPath), options: .atomic)
            return "image/png"
        }
        XCTAssertEqual(try XCTUnwrap(first).pixelSize, CGSize(width: 64, height: 64))
        XCTAssertEqual(fetchCalls.withLock { $0 }, 1)
        XCTAssertEqual(backend.preparePartCalls, 1)
        XCTAssertEqual(backend.publishPartCalls, 1)
        XCTAssertEqual(cache.stats.diskPublishCount, 1)

        // 2. After trimMemory() (L1 cleared), second load hits L2 Rust disk cache with zero network fetch.
        cache.trimMemory()
        let second = await cache.loadPenImage(
            environmentID: "env-a",
            path: "/api/assets/avatar.png",
            maxPixelDimension: 64,
            nowMs: t0 + 500
        ) { _ in
            fetchCalls.withLock { $0 += 1 }
            XCTFail("Expected L2 PenMediaDiskCache hit without network fetch")
            return "image/png"
        }
        XCTAssertEqual(try XCTUnwrap(second).pixelSize, CGSize(width: 64, height: 64))
        XCTAssertEqual(fetchCalls.withLock { $0 }, 1)
        XCTAssertEqual(cache.stats.diskHitCount, 1)

        // 3. Expired TTL (t0 + 1_000) causes L2 miss and refetches.
        cache.trimMemory()
        let refetched = await cache.loadPenImage(
            environmentID: "env-a",
            path: "/api/assets/avatar.png",
            maxPixelDimension: 64,
            nowMs: t0 + 1_000
        ) { partPath in
            fetchCalls.withLock { $0 += 1 }
            try png.write(to: URL(fileURLWithPath: partPath), options: .atomic)
            return "image/png"
        }
        XCTAssertNotNil(refetched)
        XCTAssertEqual(fetchCalls.withLock { $0 }, 2)

        // 4. Failed fetch calls abortPart and cleans up the partial file.
        let failed = await cache.loadPenImage(
            environmentID: "env-a",
            path: "/api/assets/broken.png",
            maxPixelDimension: 64,
            nowMs: t0 + 1_100
        ) { partPath in
            try Data("partial".utf8).write(to: URL(fileURLWithPath: partPath), options: .atomic)
            throw NSError(domain: "SimulatedFetchError", code: 500)
        }
        XCTAssertNil(failed)
        XCTAssertEqual(backend.abortPartPaths.count, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: backend.abortPartPaths[0]))
        XCTAssertEqual(cache.stats.diskAbortCount, 1)

        // 5. Publish failure also invokes abortPart so no orphan .part remains.
        backend.failNextPublishWith = .tooLarge
        let tooLargeEntry = cache.storeDiskBytes(
            png,
            environmentID: "env-a",
            path: "/api/assets/huge.png",
            kind: .image,
            contentType: "image/png",
            nowMs: t0 + 1_200
        )
        XCTAssertNil(tooLargeEntry)
        XCTAssertEqual(backend.abortPartPaths.count, 2)
        XCTAssertFalse(FileManager.default.fileExists(atPath: backend.abortPartPaths[1]))

        // 6. Post-purge loadPenImage does not join a stale pre-purge in-flight task (P1-4).
        let startedGate = AsyncStream<Void>.makeStream()
        let releaseGate = AsyncStream<Void>.makeStream()
        let inFlightPrePurge = Task {
            await cache.loadPenImage(
                environmentID: "env-race",
                path: "/api/assets/race.png",
                maxPixelDimension: 64,
                nowMs: t0 + 1_200
            ) { partPath in
                startedGate.continuation.yield()
                for await _ in releaseGate.stream { break }
                try png.write(to: URL(fileURLWithPath: partPath))
                return "image/png"
            }
        }
        for await _ in startedGate.stream { break }
        _ = cache.purgeEnvironment("env-race")
        let postPurgeImage = await cache.loadPenImage(
            environmentID: "env-race",
            path: "/api/assets/race.png",
            maxPixelDimension: 64,
            nowMs: t0 + 1_210
        ) { partPath in
            try png.write(to: URL(fileURLWithPath: partPath))
            return "image/png"
        }
        releaseGate.continuation.yield()
        releaseGate.continuation.finish()
        _ = await inFlightPrePurge.value
        XCTAssertEqual(try XCTUnwrap(postPurgeImage).pixelSize, CGSize(width: 64, height: 64))

        // 7. Seed env-b, then purge env-a: evicts env-a from BOTH L1 and L2 while keeping env-b intact.
        _ = await cache.loadPenImage(
            environmentID: "env-b",
            path: "/api/assets/keep.png",
            maxPixelDimension: 64,
            nowMs: t0 + 1_200
        ) { partPath in
            try png.write(to: URL(fileURLWithPath: partPath), options: .atomic)
            return "image/png"
        }
        let purged = cache.purgeEnvironment("env-a")
        XCTAssertEqual(purged, 1)
        XCTAssertTrue(backend.purgedEnvironmentIDs.contains("env-a"))
        XCTAssertNil(cache.lookupDiskEntry(environmentID: "env-a", path: "/api/assets/avatar.png", kind: .image, nowMs: t0 + 1_250))
        XCTAssertNotNil(cache.lookupDiskEntry(environmentID: "env-b", path: "/api/assets/keep.png", kind: .image, nowMs: t0 + 1_250))

        // 8. Prune and clear delegate directly to Rust backend.
        let pruneStats = try XCTUnwrap(cache.pruneDiskCache(nowMs: t0 + 1_250))
        XCTAssertEqual(pruneStats.imageCount, 2)
        XCTAssertEqual(backend.pruneCalls, 1)

        let cleared = cache.clearDiskCache()
        XCTAssertEqual(cleared, 2)
        XCTAssertEqual(backend.clearCalls, 1)
        XCTAssertEqual(try XCTUnwrap(cache.diskCacheStats(nowMs: t0 + 1_300)).imageCount, 0)
    }

    // MARK: - PAR-03: Media Studio resolveMediaFileURL Uses Range 206 Proxy Route (No Full-Blob Download)

    func testPAR03MediaStudioResolveMediaFileURLUsesRange206ProxyAndSupportsFleetRelayAndUnregister() async throws {
        let (client, bridge, socketID) = try await Self.makeConnectedProxyHubClient()
        defer { client.unregisterAllMediaProxyRoutes() }

        bridge.penHttpFetchHandler = { req, _ in
            XCTFail("resolveMediaFileURL must stream via registerMediaProxyRoute, never full-blob penHttpFetchData: \(req.path)")
            return PenHttpBinaryResponse(status: 500, contentType: "application/octet-stream", data: Data())
        }

        // Direct video playback resolves loopback proxy URL without downloading full blob.
        let directURL = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/0123456789abcdef"
        )
        XCTAssertEqual(directURL.scheme, "http")
        XCTAssertEqual(directURL.host, "127.0.0.1")
        XCTAssertTrue(bridge.recordedPenHttpFetches.isEmpty)
        XCTAssertEqual(bridge.registeredProxyRequests.count, 1)
        XCTAssertEqual(bridge.registeredProxyRequests[0].path, "/api/media-gen/file/0123456789abcdef")

        // Fleet-relayed peer appends ?machine=<peerNodeId> to proxy route request.
        bridge.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: socketID,
            rawJSON: #"{"type":"fleet","subId":"fleet-1","snapshot":{"machines":[{"penNodeId":"pennodepeer000000000000002","status":{"machine":{"nodeId":"aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee","name":"GPU Box"},"link":{"state":"connected"}}}]}}"#
        )
        client.drainQueue.sync {}

        let peerURL = try await client.resolveMediaFileURL(
            environmentId: Self.peerNodeID,
            path: "/api/media-gen/file/remotevid999"
        )
        XCTAssertEqual(peerURL.host, "127.0.0.1")
        XCTAssertEqual(bridge.registeredProxyRequests.count, 2)
        XCTAssertEqual(bridge.registeredProxyRequests[1].nodeID, Self.hubPenNodeID)
        XCTAssertEqual(
            bridge.registeredProxyRequests[1].path,
            "/api/media-gen/file/remotevid999?machine=\(Self.peerNodeID)"
        )

        // Explicit unregistration delegates to PenHttpMedia.unregisterMediaProxyRoute.
        client.unregisterMediaProxyRoute(directURL)
        XCTAssertEqual(bridge.unregisteredProxyURLs, [directURL])

        // Environment purge unregisters remaining routes for hubEnvID.
        client.unregisterMediaProxyRoutes(environmentID: Self.hubEnvID)
        XCTAssertEqual(bridge.unregisteredProxyURLs, [directURL, peerURL])
    }

    // MARK: - PAR-03: FilesBrowser fileAssetURL Streams Video & Audio via Proxy Route & Uses Disk Cache for Images

    func testPAR03FileAssetURLStreamsVideoAndAudioOverProxyAndCachesImagesInRustDiskCache() async throws {
        let (client, bridge, _) = try await Self.makeConnectedProxyHubClient()
        defer { client.unregisterAllMediaProxyRoutes() }

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave-wire-ios3-files-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let diskBackend = try FakeMediaDiskCacheBackend(rootDir: tempDir)
        let imageCache = GoatImageCache(diskCache: diskBackend)

        bridge.rpcResponder = { method, paramsJSON in
            XCTAssertEqual(method, "workspace_asset_url")
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
            let relPath = (params?["relativePath"] as? String) ?? "unknown"
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/\#(relPath)"}}"#, nil)
        }
        bridge.penHttpFetchHandler = { req, _ in
            XCTFail("Video/audio/disk-cached image must not buffer via penHttpFetchData: \(req.path)")
            return PenHttpBinaryResponse(status: 500, contentType: "application/octet-stream", data: Data())
        }

        let scope = FilesScope(environmentId: Self.hubEnvID, threadId: nil, projectId: nil, cwd: "/repo")

        // 1. Video file -> Range 206 proxy route (zero full-blob fetch).
        let videoURL = try await client.fileAssetURL(scope: scope, path: "recordings/demo.mp4", imageCache: imageCache)
        XCTAssertEqual(videoURL.scheme, "http")
        XCTAssertEqual(videoURL.host, "127.0.0.1")
        XCTAssertTrue(videoURL.path.hasSuffix("/demo.mp4"))

        // 2. Audio file -> Range 206 proxy route (zero full-blob fetch).
        let audioURL = try await client.fileAssetURL(scope: scope, path: "recordings/voice.m4a", imageCache: imageCache)
        XCTAssertEqual(audioURL.scheme, "http")
        XCTAssertEqual(audioURL.host, "127.0.0.1")
        XCTAssertTrue(audioURL.path.hasSuffix("/voice.m4a"))
        XCTAssertEqual(bridge.registeredProxyRequests.count, 2)
        XCTAssertTrue(bridge.recordedPenHttpFetches.isEmpty)

        // 3. Image file -> Rust PenMediaDiskCache (.part -> penHttpFetchToFile -> publishPart), then L2 hit on repeat.
        let imageURL1 = try await client.fileAssetURL(scope: scope, path: "shots/preview.png", imageCache: imageCache)
        XCTAssertTrue(imageURL1.isFileURL)
        XCTAssertTrue(FileManager.default.fileExists(atPath: imageURL1.path))
        XCTAssertEqual(bridge.fetchToFileCalls.count, 1)
        XCTAssertEqual(diskBackend.publishPartCalls, 1)

        let imageURL2 = try await client.fileAssetURL(scope: scope, path: "shots/preview.png", imageCache: imageCache)
        XCTAssertEqual(imageURL2, imageURL1)
        XCTAssertEqual(bridge.fetchToFileCalls.count, 1, "Second image request must hit Rust PenMediaDiskCache")
    }

    // MARK: - RS-4: downloadMediaFile Uses PenMediaDiskCache Atomic .part + Preserves Share Extension

    func testRS4DownloadMediaFileUsesDiskCacheAndPreservesCanonicalExtension() async throws {
        let (client, bridge, _) = try await Self.makeConnectedProxyHubClient()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave-wire-ios3-dl-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let diskBackend = try FakeMediaDiskCacheBackend(rootDir: tempDir)
        let imageCache = GoatImageCache(diskCache: diskBackend)

        bridge.fetchToFileHandler = { _, sinkPath, _ in
            let mp4Bytes = Data([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70])
            try mp4Bytes.write(to: URL(fileURLWithPath: sinkPath), options: .atomic)
            return PenHttpSinkResponse(status: 200, contentType: "video/mp4", bytesWritten: UInt64(mp4Bytes.count))
        }

        let first = try await client.downloadMediaFile(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/abc123def456",
            fileName: nil,
            mimeType: nil,
            imageCache: imageCache
        )
        defer { try? FileManager.default.removeItem(at: first.localFileURL) }
        XCTAssertTrue(first.localFileURL.isFileURL)
        XCTAssertEqual(first.localFileURL.pathExtension, "mp4")
        XCTAssertEqual(bridge.fetchToFileCalls.count, 1)
        XCTAssertEqual(diskBackend.publishPartCalls, 1)

        // Second download hits Rust disk cache without re-fetching over Pen HTTP.
        let second = try await client.downloadMediaFile(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/abc123def456",
            fileName: nil,
            mimeType: nil,
            imageCache: imageCache
        )
        defer { try? FileManager.default.removeItem(at: second.localFileURL) }
        XCTAssertEqual(second.localFileURL.pathExtension, "mp4")
        XCTAssertEqual(bridge.fetchToFileCalls.count, 1)

        // P1-3: Oversized video (> maxVideoBytes cap) bypasses bounded cache cleanly without failing Share.
        let tinyCapDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave-wire-ios3-oversize-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tinyCapDir) }
        let tinyCapBackend = try FakeMediaDiskCacheBackend(rootDir: tinyCapDir, maxImageBytes: 4, maxVideoBytes: 4)
        let tinyCapCache = GoatImageCache(diskCache: tinyCapBackend)
        let oversized = try await client.downloadMediaFile(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/hugevid999",
            fileName: nil,
            mimeType: nil,
            imageCache: tinyCapCache
        )
        defer { try? FileManager.default.removeItem(at: oversized.localFileURL) }
        XCTAssertEqual(oversized.localFileURL.pathExtension, "mp4")
        XCTAssertTrue(FileManager.default.fileExists(atPath: oversized.localFileURL.path))
        XCTAssertEqual(tinyCapBackend.publishPartCalls, 0, "Oversized export must bypass bounded cache publish")

        // P1-2: Media Studio thumbnail resolveMediaFileURL populates Rust PenMediaDiskCache (not MediaProxy).
        bridge.fetchToFileHandler = { _, sinkPath, _ in
            let pngBytes = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
            try pngBytes.write(to: URL(fileURLWithPath: sinkPath))
            return PenHttpSinkResponse(status: 200, contentType: "image/png", bytesWritten: UInt64(pngBytes.count))
        }
        let thumbURL1 = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/thumb-item-1?thumb=1",
            imageCache: imageCache
        )
        XCTAssertTrue(thumbURL1.isFileURL)
        XCTAssertTrue(bridge.registeredProxyRequests.isEmpty, "Thumbnails must use PenMediaDiskCache, not MediaProxy")
        let fetchCountBeforeHit = bridge.fetchToFileCalls.count
        let thumbURL2 = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/thumb-item-1?thumb=1",
            imageCache: imageCache
        )
        XCTAssertEqual(thumbURL2, thumbURL1)
        XCTAssertEqual(bridge.fetchToFileCalls.count, fetchCountBeforeHit, "Repeat thumbnail must hit L2 Rust disk cache")
    }

    // MARK: - Security & Bound Guards

    func testPAR03RejectsNonLoopbackProxyURLAndProtectsActiveStreamsFromStaleEviction() async throws {
        let (client, bridge, _) = try await Self.makeConnectedProxyHubClient()
        defer { client.unregisterAllMediaProxyRoutes() }

        // Non-loopback URL must be rejected fail-closed.
        bridge.registerProxyHandler = { _ in
            URL(string: "https://evil.example/m/tok/r1/video.mp4")!
        }
        do {
            _ = try await client.resolveMediaFileURL(environmentId: Self.hubEnvID, path: "/api/media-gen/file/bad")
            XCTFail("Expected non-loopback proxy URL to be rejected")
        } catch {
            // Expected fail-closed error
        }

        // P1-1: Registering > 64 routes must NOT prematurely unregister route #0 (Rust MediaProxy owns access-time LRU),
        // while rotating the same key to a new URL DOES unregister the replaced URL.
        bridge.registerProxyHandler = nil
        let firstURL = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/active-video.mp4"
        )
        for idx in 1..<66 {
            _ = try await client.resolveMediaFileURL(
                environmentId: Self.hubEnvID,
                path: "/api/media-gen/file/clip-\(idx).mp4"
            )
        }
        XCTAssertFalse(
            bridge.unregisteredProxyURLs.contains(firstURL),
            "Swift registry must not kill actively playing Rust MediaProxy routes on registration-order cap"
        )

        let rotatedFirst = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/clip-65.mp4"
        )
        let rotatedSecond = try await client.resolveMediaFileURL(
            environmentId: Self.hubEnvID,
            path: "/api/media-gen/file/clip-65.mp4"
        )
        XCTAssertNotEqual(rotatedFirst, rotatedSecond)
        XCTAssertTrue(
            bridge.unregisteredProxyURLs.contains(rotatedFirst),
            "Rotating the same route key to a new URL must unregister the superseded URL"
        )

        // P1-1: Environment purge during in-flight registration fences & immediately unregisters the late route.
        let regStarted = AsyncStream<Void>.makeStream()
        let regRelease = AsyncStream<Void>.makeStream()
        let lateURL = URL(string: "http://127.0.0.1:49152/m/tok/late-route/video.mp4")!
        bridge.registerProxyHandler = { _ in
            regStarted.continuation.yield()
            for await _ in regRelease.stream { break }
            return lateURL
        }
        let inFlightReg = Task {
            try await client.resolveMediaFileURL(
                environmentId: Self.hubEnvID,
                path: "/api/media-gen/file/raced-video.mp4"
            )
        }
        for await _ in regStarted.stream { break }
        client.unregisterMediaProxyRoutes(environmentID: Self.hubEnvID)
        regRelease.continuation.yield()
        regRelease.continuation.finish()
        do {
            _ = try await inFlightReg.value
            XCTFail("Expected registration fenced by concurrent environment purge to throw CancellationError")
        } catch is CancellationError {
            // Expected
        }
        XCTAssertTrue(
            bridge.unregisteredProxyURLs.contains(lateURL),
            "Late route completed after environment purge must be unregistered immediately"
        )
    }

    // MARK: - Source Audit: Exact UniFFI Signatures Wired & Local Swift Disk Eviction Deleted

    func testExactRustUniFFISignaturesWiredAndSwiftPruneTempDirectoryDeleted() throws {
        let root = URL(fileURLWithPath: "\(#filePath)")
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()

        let imageCacheSrc = try String(contentsOf: root.appendingPathComponent("Sources/Core/Media/GoatImageCache.swift"), encoding: .utf8)
        for symbol in [
            "defaultPenMediaDiskCacheConfig",
            "PenMediaDiskCache(",
            "cacheKey(",
            "preparePartPath(",
            "publishPart(",
            "lookup(",
            "abortPart(",
            "purgeEnvironment(",
            "prune(",
            "clear()",
        ] {
            XCTAssertTrue(imageCacheSrc.contains(symbol), "GoatImageCache.swift must wire Rust PenMediaDiskCache.\(symbol)")
        }

        let mediaStudioSrc = try String(contentsOf: root.appendingPathComponent("Sources/Core/Media/LiveGoatCoreClient+MediaStudio.swift"), encoding: .utf8)
        XCTAssertTrue(mediaStudioSrc.contains("registerMediaProxyRoute("))
        XCTAssertTrue(mediaStudioSrc.contains("unregisterMediaProxyRoute("))
        XCTAssertTrue(mediaStudioSrc.contains("fetchToSink("))
        XCTAssertFalse(mediaStudioSrc.contains("pruneTempDirectory"), "Local Swift pruneTempDirectory eviction must be deleted")

        let filesSrc = try String(contentsOf: root.appendingPathComponent("Sources/Features/DevTools/LiveGoatCoreClient+FilesAndTerminal.swift"), encoding: .utf8)
        XCTAssertFalse(filesSrc.contains("pruneTempDirectory"), "Local Swift pruneTempDirectory eviction must be deleted")
    }
}
