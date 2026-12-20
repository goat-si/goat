import CryptoKit
import Foundation
import os
#if canImport(GoatClientCore)
import GoatClientCore
#endif

#if canImport(GoatClientCore)
private extension GoatMediaCacheKind {
    var ffiValue: PenMediaCacheKind {
        switch self {
        case .image: return .image
        case .video: return .video
        }
    }

    init(ffiValue: PenMediaCacheKind) {
        switch ffiValue {
        case .image: self = .image
        case .video: self = .video
        }
    }
}

/// Production disk-cache backend backed directly by UniFFI `GoatClientCore.PenMediaDiskCache`.
public final class RustPenMediaDiskCacheBackend: GoatMediaDiskCacheBackend, @unchecked Sendable {
    private let cache: PenMediaDiskCache

    public init(mediaCacheDir: String) throws {
        let ffiConfig = defaultPenMediaDiskCacheConfig(mediaCacheDir: mediaCacheDir)
        self.cache = try PenMediaDiskCache(config: ffiConfig)
    }

    public init(config: GoatMediaDiskCacheConfig) throws {
        let ffiConfig = PenMediaDiskCacheConfig(
            mediaCacheDir: config.mediaCacheDir,
            maxImages: config.maxImages,
            maxImageBytes: config.maxImageBytes,
            maxVideos: config.maxVideos,
            maxVideoBytes: config.maxVideoBytes,
            ttlMs: config.ttlMs
        )
        self.cache = try PenMediaDiskCache(config: ffiConfig)
    }

    public static func liveDefault() -> RustPenMediaDiskCacheBackend? {
        guard let cachesDir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first else {
            return nil
        }
        let dir = cachesDir.appendingPathComponent("goat-pen-media-cache", isDirectory: true)
        return try? RustPenMediaDiskCacheBackend(mediaCacheDir: dir.path)
    }

    public func config() -> GoatMediaDiskCacheConfig {
        let cfg = cache.config()
        return GoatMediaDiskCacheConfig(
            mediaCacheDir: cfg.mediaCacheDir,
            maxImages: cfg.maxImages,
            maxImageBytes: cfg.maxImageBytes,
            maxVideos: cfg.maxVideos,
            maxVideoBytes: cfg.maxVideoBytes,
            ttlMs: cfg.ttlMs
        )
    }

    public func cacheKey(environmentID: String, path: String, kind: GoatMediaCacheKind) throws -> String {
        try cache.cacheKey(environmentId: environmentID, path: path, kind: kind.ffiValue)
    }

    public func preparePartPath(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind
    ) throws -> GoatMediaDiskCacheReservation {
        let res = try cache.preparePartPath(environmentId: environmentID, path: path, kind: kind.ffiValue)
        return GoatMediaDiskCacheReservation(cacheKey: res.cacheKey, partPath: res.partPath, finalPath: res.finalPath)
    }

    public func publishPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry {
        Self.mapEntry(try cache.publishPart(
            environmentId: environmentID,
            path: path,
            kind: kind.ffiValue,
            partPath: partPath,
            contentType: contentType,
            nowMs: nowMs
        ))
    }

    public func lookup(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry? {
        try cache.lookup(environmentId: environmentID, path: path, kind: kind.ffiValue, nowMs: nowMs).map(Self.mapEntry)
    }

    public func abortPart(partPath: String) -> Bool {
        cache.abortPart(partPath: partPath)
    }

    public func purgeEnvironment(environmentID: String) throws -> UInt32 {
        try cache.purgeEnvironment(environmentId: environmentID)
    }

    public func prune(nowMs: Int64) throws -> GoatMediaDiskCacheStats {
        Self.mapStats(try cache.prune(nowMs: nowMs))
    }

    public func stats(nowMs: Int64) throws -> GoatMediaDiskCacheStats {
        Self.mapStats(try cache.stats(nowMs: nowMs))
    }

    public func clear() throws -> UInt32 {
        try cache.clear()
    }

    private static func mapEntry(_ entry: PenMediaDiskCacheEntry) -> GoatMediaDiskCacheEntry {
        GoatMediaDiskCacheEntry(
            cacheKey: entry.cacheKey,
            environmentID: entry.environmentId,
            path: entry.path,
            kind: GoatMediaCacheKind(ffiValue: entry.kind),
            filePath: entry.filePath,
            contentType: entry.contentType,
            sizeBytes: entry.sizeBytes,
            createdAtMs: entry.createdAtMs,
            lastAccessedAtMs: entry.lastAccessedAtMs,
            expiresAtMs: entry.expiresAtMs
        )
    }

    private static func mapStats(_ stats: PenMediaDiskCacheStats) -> GoatMediaDiskCacheStats {
        GoatMediaDiskCacheStats(
            imageCount: stats.imageCount,
            imageBytes: stats.imageBytes,
            videoCount: stats.videoCount,
            videoBytes: stats.videoBytes,
            evictedEntries: stats.evictedEntries
        )
    }
}
#endif

private final class GoatCachedImageBox: NSObject {
    let image: GoatCachedImage
    init(_ image: GoatCachedImage) { self.image = image }
}

/// Thin memory-bounded L1 `NSCache` for decoded bitmaps (120Hz off-main ImageIO decompression +
/// in-flight request deduplication) backed by Rust `PenMediaDiskCache` (`RS-4`) for all L2 disk
/// persistence, atomic `.part` publish, LRU/size quotas, 7-day TTL, and environment purge.
public final class GoatImageCache: @unchecked Sendable {
    public static let shared = GoatImageCache()
    public static let defaultCountLimit = 180
    public static let defaultTotalCostLimit = 64 * 1024 * 1024
    public static let defaultMaxDownloadBytes = 32 * 1024 * 1024

    public struct Stats: Sendable, Equatable {
        public var hitCount: Int = 0
        public var missCount: Int = 0
        public var decodeCount: Int = 0
        public var inFlightJoinCount: Int = 0
        public var trimCount: Int = 0
        public var decodedOffMainThreadCount: Int = 0
        public var diskHitCount: Int = 0
        public var diskMissCount: Int = 0
        public var diskPublishCount: Int = 0
        public var diskAbortCount: Int = 0
        public var diskPurgeCount: Int = 0
    }

    private struct LockState {
        var inFlight: [String: (id: UUID, task: Task<GoatCachedImage?, Never>)] = [:]
        var inFlightEnvByKey: [String: String] = [:]
        var trimGeneration: UInt64 = 0
        var envKeys: [String: Set<String>] = [:]
        var envPurgeGeneration: [String: UInt64] = [:]
        var stats = Stats()
    }

    private let cache = NSCache<NSString, GoatCachedImageBox>()
    private let lock = OSAllocatedUnfairLock(initialState: LockState())
    private let diskMutationLock = NSLock()
    public let countLimit: Int
    public let totalCostLimit: Int
    public let diskCache: (any GoatMediaDiskCacheBackend)?
    private let maxDownloadBytes: Int

    public static func makeDefaultDiskCache() -> (any GoatMediaDiskCacheBackend)? {
        #if canImport(GoatClientCore)
        return RustPenMediaDiskCacheBackend.liveDefault()
        #else
        return nil
        #endif
    }

    public static func currentEpochMs() -> Int64 {
        Int64(max(0, Date().timeIntervalSince1970 * 1000.0))
    }

    public init(
        countLimit: Int = defaultCountLimit,
        totalCostLimit: Int = defaultTotalCostLimit,
        maxDownloadBytes: Int = defaultMaxDownloadBytes,
        diskCache: (any GoatMediaDiskCacheBackend)? = GoatImageCache.makeDefaultDiskCache()
    ) {
        let clampedCount = max(1, countLimit)
        let clampedCost = max(1, totalCostLimit)
        self.countLimit = clampedCount
        self.totalCostLimit = clampedCost
        self.maxDownloadBytes = max(1, maxDownloadBytes)
        self.diskCache = diskCache
        self.cache.countLimit = clampedCount
        self.cache.totalCostLimit = clampedCost
        self.cache.name = "si.goat.goat2.image-cache"
    }

    public var stats: Stats { lock.withLock { $0.stats } }

    public static func dataCacheKey(for data: Data, maxPixelDimension: Int? = nil) -> String {
        let hex = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        return "data|\(data.count)|\(maxPixelDimension ?? 0)|\(hex)"
    }

    public static func urlCacheKey(for url: URL, maxPixelDimension: Int? = nil) -> String {
        "url|\(maxPixelDimension ?? 0)|\(url.absoluteString)"
    }

    public func diskCacheKey(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image
    ) -> String? {
        try? diskCache?.cacheKey(environmentID: environmentID, path: path, kind: kind)
    }

    public func lookupDiskEntry(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image,
        nowMs: Int64 = GoatImageCache.currentEpochMs()
    ) -> GoatMediaDiskCacheEntry? {
        guard let diskCache else { return nil }
        if let entry = try? diskCache.lookup(environmentID: environmentID, path: path, kind: kind, nowMs: nowMs) {
            lock.withLock { $0.stats.diskHitCount += 1 }
            return entry
        }
        lock.withLock { $0.stats.diskMissCount += 1 }
        return nil
    }

    public func prepareDiskPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image
    ) throws -> GoatMediaDiskCacheReservation? {
        try diskCache?.preparePartPath(environmentID: environmentID, path: path, kind: kind)
    }

    public func publishDiskPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image,
        partPath: String,
        contentType: String,
        nowMs: Int64 = GoatImageCache.currentEpochMs()
    ) throws -> GoatMediaDiskCacheEntry? {
        guard let diskCache else { return nil }
        let entry = try diskCache.publishPart(
            environmentID: environmentID, path: path, kind: kind,
            partPath: partPath, contentType: contentType, nowMs: nowMs
        )
        lock.withLock { $0.stats.diskPublishCount += 1 }
        return entry
    }

    @discardableResult
    public func abortDiskPart(partPath: String) -> Bool {
        guard let diskCache else { return false }
        let removed = diskCache.abortPart(partPath: partPath)
        if removed { lock.withLock { $0.stats.diskAbortCount += 1 } }
        return removed
    }

    /// Writes `data` to a Rust-reserved `.part` file and atomically publishes it, aborting on any failure.
    public func storeDiskBytes(
        _ data: Data,
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image,
        contentType: String,
        nowMs: Int64 = GoatImageCache.currentEpochMs()
    ) -> GoatMediaDiskCacheEntry? {
        guard !data.isEmpty,
              let reservation = try? prepareDiskPart(environmentID: environmentID, path: path, kind: kind) else {
            return nil
        }
        do {
            try data.write(to: URL(fileURLWithPath: reservation.partPath))
            let normalizedType = contentType.trimmingCharacters(in: .whitespacesAndNewlines)
            return try publishDiskPart(
                environmentID: environmentID, path: path, kind: kind,
                partPath: reservation.partPath,
                contentType: normalizedType.isEmpty ? "application/octet-stream" : normalizedType,
                nowMs: nowMs
            )
        } catch {
            _ = abortDiskPart(partPath: reservation.partPath)
            return nil
        }
    }

    /// Loads a Pen-hosted image through L1 `NSCache` -> L2 Rust `PenMediaDiskCache` -> `fetchToPart`,
    /// atomically publishing `.part` files on success and aborting them on failure or purge.
    public func loadPenImage(
        environmentID: String,
        path: String,
        maxPixelDimension: Int? = nil,
        nowMs: Int64 = GoatImageCache.currentEpochMs(),
        fetchToPart: @escaping @Sendable (_ partPath: String) async throws -> String
    ) async -> GoatCachedImage? {
        let baseKey = diskCacheKey(environmentID: environmentID, path: path, kind: .image)
            ?? "pen|\(environmentID)|\(path)"
        let l1Key = "\(baseKey)|\(maxPixelDimension ?? 0)"
        let diskImageCap = diskCache.map { Int(min($0.config().maxImageBytes, UInt64(Int.max))) } ?? 0
        let maxReadBytes = max(self.maxDownloadBytes, diskImageCap)

        return await coalescedLoad(key: l1Key, environmentID: environmentID) { [weak self] envGeneration in
            guard let self else { return nil }
            guard let fileURL = await self.resolveOrFetchPenDiskFile(
                environmentID: environmentID,
                path: path,
                nowMs: nowMs,
                envGeneration: envGeneration,
                fetchToPart: fetchToPart
            ) else {
                return nil
            }
            guard let data = await Self.fetchBytesOffMainThread(url: fileURL, maxBytes: maxReadBytes, session: .shared),
                  !data.isEmpty else {
                return nil
            }
            return Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
        }
    }

    /// Evicts all L1 bitmaps, detaches/cancels in-flight tasks, and purges L2 Rust disk entries for `environmentID`.
    @discardableResult
    public func purgeEnvironment(_ environmentID: String) -> UInt32 {
        diskMutationLock.withLock {
            let tasksToCancel: [Task<GoatCachedImage?, Never>] = lock.withLock { state in
                state.envPurgeGeneration[environmentID, default: 0] &+= 1
                if let keys = state.envKeys.removeValue(forKey: environmentID) {
                    for key in keys { cache.removeObject(forKey: key as NSString) }
                }
                var canceled: [Task<GoatCachedImage?, Never>] = []
                for key in state.inFlightEnvByKey.compactMap({ $0.value == environmentID ? $0.key : nil }) {
                    state.inFlightEnvByKey.removeValue(forKey: key)
                    if let flight = state.inFlight.removeValue(forKey: key) { canceled.append(flight.task) }
                }
                state.stats.diskPurgeCount += 1
                return canceled
            }
            for task in tasksToCancel { task.cancel() }
            return (try? diskCache?.purgeEnvironment(environmentID: environmentID)) ?? 0
        }
    }

    @discardableResult
    public func pruneDiskCache(nowMs: Int64 = GoatImageCache.currentEpochMs()) -> GoatMediaDiskCacheStats? {
        try? diskCache?.prune(nowMs: nowMs)
    }

    public func diskCacheStats(nowMs: Int64 = GoatImageCache.currentEpochMs()) -> GoatMediaDiskCacheStats? {
        try? diskCache?.stats(nowMs: nowMs)
    }

    @discardableResult
    public func clearDiskCache() -> UInt32 {
        trimMemory()
        return (try? diskCache?.clear()) ?? 0
    }

    public func cachedImage(forKey key: String) -> GoatCachedImage? {
        guard let box = cache.object(forKey: key as NSString) else { return nil }
        lock.withLock { $0.stats.hitCount += 1 }
        return box.image
    }

    public func removeCachedImage(forKey key: String) {
        cache.removeObject(forKey: key as NSString)
    }

    public func trimMemory() {
        lock.withLock { state in
            state.trimGeneration &+= 1
            state.stats.trimCount += 1
            state.envKeys.removeAll()
            cache.removeAllObjects()
        }
    }

    public func decode(
        data: Data,
        key: String? = nil,
        maxPixelDimension: Int? = nil
    ) async -> GoatCachedImage? {
        guard !data.isEmpty else { return nil }
        let cacheKey = key ?? Self.dataCacheKey(for: data, maxPixelDimension: maxPixelDimension)
        return await coalescedLoad(key: cacheKey, environmentID: nil) { _ in
            Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
        }
    }

    public func load(
        url: URL,
        key: String? = nil,
        maxPixelDimension: Int? = nil,
        session: URLSession = .shared
    ) async -> GoatCachedImage? {
        let cacheKey = key ?? Self.urlCacheKey(for: url, maxPixelDimension: maxPixelDimension)
        let maxBytes = self.maxDownloadBytes
        return await coalescedLoad(key: cacheKey, environmentID: nil) { _ in
            guard let data = await Self.fetchBytesOffMainThread(url: url, maxBytes: maxBytes, session: session),
                  !data.isEmpty else {
                return nil
            }
            return Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
        }
    }

    // MARK: - Coalesced In-Flight Execution

    private func coalescedLoad(
        key: String,
        environmentID: String?,
        work: @escaping @Sendable (_ envGeneration: UInt64) async -> (image: GoatCachedImage?, offMainThread: Bool)?
    ) async -> GoatCachedImage? {
        if let hit = cachedImage(forKey: key) { return hit }

        let task: Task<GoatCachedImage?, Never> = lock.withLock { state in
            if let hit = cache.object(forKey: key as NSString)?.image {
                state.stats.hitCount += 1
                return Task<GoatCachedImage?, Never> { hit }
            }
            if let existing = state.inFlight[key] {
                state.stats.inFlightJoinCount += 1
                return existing.task
            }
            let generation = state.trimGeneration
            let envGeneration = environmentID.flatMap { state.envPurgeGeneration[$0] } ?? 0
            let flightID = UUID()
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                guard let result = await work(envGeneration) else {
                    self?.clearInFlight(key: key, flightID: flightID)
                    return nil
                }
                guard let self else { return result.image }
                self.finishInFlight(
                    key: key,
                    flightID: flightID,
                    generation: generation,
                    environmentID: environmentID,
                    envGeneration: envGeneration,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[key] = (id: flightID, task: created)
            if let environmentID { state.inFlightEnvByKey[key] = environmentID }
            return created
        }

        return await task.value
    }

    private func resolveOrFetchPenDiskFile(
        environmentID: String,
        path: String,
        nowMs: Int64,
        envGeneration: UInt64,
        fetchToPart: @escaping @Sendable (_ partPath: String) async throws -> String
    ) async -> URL? {
        if let entry = lookupDiskEntry(environmentID: environmentID, path: path, kind: .image, nowMs: nowMs) {
            return URL(fileURLWithPath: entry.filePath)
        }
        guard let reservation = try? prepareDiskPart(environmentID: environmentID, path: path, kind: .image) else {
            return nil
        }
        do {
            let normalizedType = (try await fetchToPart(reservation.partPath))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let published: GoatMediaDiskCacheEntry? = diskMutationLock.withLock {
                guard !Task.isCancelled, isEnvGenerationCurrent(environmentID, expected: envGeneration) else {
                    _ = abortDiskPart(partPath: reservation.partPath)
                    return nil
                }
                do {
                    let entry = try publishDiskPart(
                        environmentID: environmentID,
                        path: path,
                        kind: .image,
                        partPath: reservation.partPath,
                        contentType: normalizedType.isEmpty ? "application/octet-stream" : normalizedType,
                        nowMs: nowMs
                    )
                    if entry == nil { _ = abortDiskPart(partPath: reservation.partPath) }
                    return entry
                } catch {
                    _ = abortDiskPart(partPath: reservation.partPath)
                    return nil
                }
            }
            return published.map { URL(fileURLWithPath: $0.filePath) }
        } catch {
            _ = abortDiskPart(partPath: reservation.partPath)
            return nil
        }
    }

    private func isEnvGenerationCurrent(_ environmentID: String, expected: UInt64) -> Bool {
        lock.withLock { ($0.envPurgeGeneration[environmentID] ?? 0) == expected }
    }

    private func clearInFlight(key: String, flightID: UUID) {
        lock.withLock { state in
            if state.inFlight[key]?.id == flightID {
                _ = state.inFlight.removeValue(forKey: key)
                _ = state.inFlightEnvByKey.removeValue(forKey: key)
            }
        }
    }

    private func finishInFlight(
        key: String,
        flightID: UUID,
        generation: UInt64,
        environmentID: String?,
        envGeneration: UInt64,
        image: GoatCachedImage?,
        wasOffMainThread: Bool
    ) {
        lock.withLock { state in
            if state.inFlight[key]?.id == flightID {
                _ = state.inFlight.removeValue(forKey: key)
                _ = state.inFlightEnvByKey.removeValue(forKey: key)
            }
            guard let image else { return }
            state.stats.decodeCount += 1
            if wasOffMainThread { state.stats.decodedOffMainThreadCount += 1 }
            let envMatches = environmentID.map { (state.envPurgeGeneration[$0] ?? 0) == envGeneration } ?? true
            if state.trimGeneration == generation, envMatches, image.costBytes <= totalCostLimit {
                cache.setObject(GoatCachedImageBox(image), forKey: key as NSString, cost: image.costBytes)
                if let environmentID { state.envKeys[environmentID, default: []].insert(key) }
            }
        }
    }
}
