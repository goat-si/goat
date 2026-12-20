import CryptoKit
import Foundation
import ImageIO
import os
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if canImport(UIKit)
import UIKit
public typealias GoatPlatformImage = UIImage
#elseif canImport(AppKit)
import AppKit
public typealias GoatPlatformImage = NSImage
#endif

// MARK: - Rust PenMediaDiskCache (RS-4) Mirror Types & Backend Protocol

/// Bucket kind mirroring Rust `PenMediaCacheKind` (`crates/goat2-client-ffi/src/pen_http_media_ffi/records.rs`).
public enum GoatMediaCacheKind: String, Sendable, Equatable {
    case image
    case video
}

/// Configuration mirroring Rust `PenMediaDiskCacheConfig` (100 images / 48 MiB, 12 videos / 96 MiB, 7d TTL).
public struct GoatMediaDiskCacheConfig: Sendable, Equatable {
    public static let defaultMaxImages: UInt32 = 100
    public static let defaultMaxImageBytes: UInt64 = 48 * 1024 * 1024
    public static let defaultMaxVideos: UInt32 = 12
    public static let defaultMaxVideoBytes: UInt64 = 96 * 1024 * 1024
    public static let defaultTTLMs: UInt64 = 7 * 24 * 60 * 60 * 1000

    public let mediaCacheDir: String
    public let maxImages: UInt32
    public let maxImageBytes: UInt64
    public let maxVideos: UInt32
    public let maxVideoBytes: UInt64
    public let ttlMs: UInt64

    public init(
        mediaCacheDir: String,
        maxImages: UInt32 = defaultMaxImages,
        maxImageBytes: UInt64 = defaultMaxImageBytes,
        maxVideos: UInt32 = defaultMaxVideos,
        maxVideoBytes: UInt64 = defaultMaxVideoBytes,
        ttlMs: UInt64 = defaultTTLMs
    ) {
        self.mediaCacheDir = mediaCacheDir
        self.maxImages = maxImages
        self.maxImageBytes = maxImageBytes
        self.maxVideos = maxVideos
        self.maxVideoBytes = maxVideoBytes
        self.ttlMs = ttlMs
    }
}

/// Reserved `.part` sink path and final `.bin` path mirroring Rust `PenMediaDiskCacheReservation`.
public struct GoatMediaDiskCacheReservation: Sendable, Equatable {
    public let cacheKey: String
    public let partPath: String
    public let finalPath: String

    public init(cacheKey: String, partPath: String, finalPath: String) {
        self.cacheKey = cacheKey
        self.partPath = partPath
        self.finalPath = finalPath
    }
}

/// Persisted disk-cache entry mirroring Rust `PenMediaDiskCacheEntry`.
public struct GoatMediaDiskCacheEntry: Sendable, Equatable {
    public let cacheKey: String
    public let environmentID: String
    public let path: String
    public let kind: GoatMediaCacheKind
    public let filePath: String
    public let contentType: String
    public let sizeBytes: UInt64
    public let createdAtMs: Int64
    public let lastAccessedAtMs: Int64
    public let expiresAtMs: Int64

    public init(
        cacheKey: String,
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        filePath: String,
        contentType: String,
        sizeBytes: UInt64,
        createdAtMs: Int64,
        lastAccessedAtMs: Int64,
        expiresAtMs: Int64
    ) {
        self.cacheKey = cacheKey
        self.environmentID = environmentID
        self.path = path
        self.kind = kind
        self.filePath = filePath
        self.contentType = contentType
        self.sizeBytes = sizeBytes
        self.createdAtMs = createdAtMs
        self.lastAccessedAtMs = lastAccessedAtMs
        self.expiresAtMs = expiresAtMs
    }
}

/// Live counts and byte totals mirroring Rust `PenMediaDiskCacheStats`.
public struct GoatMediaDiskCacheStats: Sendable, Equatable {
    public let imageCount: UInt32
    public let imageBytes: UInt64
    public let videoCount: UInt32
    public let videoBytes: UInt64
    public let evictedEntries: UInt32

    public init(
        imageCount: UInt32 = 0,
        imageBytes: UInt64 = 0,
        videoCount: UInt32 = 0,
        videoBytes: UInt64 = 0,
        evictedEntries: UInt32 = 0
    ) {
        self.imageCount = imageCount
        self.imageBytes = imageBytes
        self.videoCount = videoCount
        self.videoBytes = videoBytes
        self.evictedEntries = evictedEntries
    }
}

/// Seam delegating all persistent media disk caching (atomic `.part` publish, LRU/size quotas,
/// 7-day TTL, and environment purge) to Rust `PenMediaDiskCache`.
public protocol GoatMediaDiskCacheBackend: AnyObject, Sendable {
    func config() -> GoatMediaDiskCacheConfig
    func cacheKey(environmentID: String, path: String, kind: GoatMediaCacheKind) throws -> String
    func preparePartPath(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind
    ) throws -> GoatMediaDiskCacheReservation
    func publishPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry
    func lookup(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry?
    func abortPart(partPath: String) -> Bool
    func purgeEnvironment(environmentID: String) throws -> UInt32
    func prune(nowMs: Int64) throws -> GoatMediaDiskCacheStats
    func stats(nowMs: Int64) throws -> GoatMediaDiskCacheStats
    func clear() throws -> UInt32
}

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
        return GoatMediaDiskCacheReservation(
            cacheKey: res.cacheKey,
            partPath: res.partPath,
            finalPath: res.finalPath
        )
    }

    public func publishPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry {
        let entry = try cache.publishPart(
            environmentId: environmentID,
            path: path,
            kind: kind.ffiValue,
            partPath: partPath,
            contentType: contentType,
            nowMs: nowMs
        )
        return Self.mapEntry(entry)
    }

    public func lookup(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry? {
        try cache.lookup(
            environmentId: environmentID,
            path: path,
            kind: kind.ffiValue,
            nowMs: nowMs
        ).map(Self.mapEntry)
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

/// Immutable decoded bitmap + natural dimensions stored in `GoatImageCache`.
public struct GoatCachedImage: @unchecked Sendable {
    public let platformImage: GoatPlatformImage
    public let pixelSize: CGSize
    public let costBytes: Int

    public init(platformImage: GoatPlatformImage, pixelSize: CGSize, costBytes: Int? = nil) {
        self.platformImage = platformImage
        self.pixelSize = pixelSize
        let computedCost = max(1, Int(max(1, pixelSize.width) * max(1, pixelSize.height) * 4))
        self.costBytes = max(1, costBytes ?? computedCost)
    }

    public var swiftUIImage: Image {
        #if canImport(UIKit)
        Image(uiImage: platformImage)
        #elseif canImport(AppKit)
        Image(nsImage: platformImage)
        #endif
    }

    public var aspectRatio: CGFloat? {
        guard pixelSize.width > 0, pixelSize.height > 0 else { return nil }
        let ratio = pixelSize.width / pixelSize.height
        return ratio.isFinite && ratio > 0 ? ratio : nil
    }
}

private final class GoatCachedImageBox: NSObject {
    let image: GoatCachedImage

    init(_ image: GoatCachedImage) {
        self.image = image
    }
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

    /// Snapshot of cache counters for diagnostics and unit tests.
    public var stats: Stats {
        lock.withLock { $0.stats }
    }

    /// Deterministic cache key for inline image bytes.
    public static func dataCacheKey(for data: Data, maxPixelDimension: Int? = nil) -> String {
        let digest = SHA256.hash(data: data)
        let hex = digest.map { String(format: "%02x", $0) }.joined()
        return "data|\(data.count)|\(maxPixelDimension ?? 0)|\(hex)"
    }

    /// Deterministic cache key for a remote or file URL.
    public static func urlCacheKey(for url: URL, maxPixelDimension: Int? = nil) -> String {
        "url|\(maxPixelDimension ?? 0)|\(url.absoluteString)"
    }

    /// Deterministic Rust `PenMediaDiskCache` key for `(environmentID, path, kind)`.
    public func diskCacheKey(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image
    ) -> String? {
        try? diskCache?.cacheKey(environmentID: environmentID, path: path, kind: kind)
    }

    /// Looks up a non-expired L2 disk-cached media entry via Rust `PenMediaDiskCache.lookup`.
    public func lookupDiskEntry(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image,
        nowMs: Int64 = GoatImageCache.currentEpochMs()
    ) -> GoatMediaDiskCacheEntry? {
        guard let diskCache else { return nil }
        if let entry = try? diskCache.lookup(
            environmentID: environmentID,
            path: path,
            kind: kind,
            nowMs: nowMs
        ) {
            lock.withLock { $0.stats.diskHitCount += 1 }
            return entry
        }
        lock.withLock { $0.stats.diskMissCount += 1 }
        return nil
    }

    /// Reserves a confined `.part` sink path via Rust `PenMediaDiskCache.preparePartPath`.
    public func prepareDiskPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind = .image
    ) throws -> GoatMediaDiskCacheReservation? {
        try diskCache?.preparePartPath(environmentID: environmentID, path: path, kind: kind)
    }

    /// Atomically publishes a `.part` file into Rust `PenMediaDiskCache` with LRU/size/TTL enforcement.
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
            environmentID: environmentID,
            path: path,
            kind: kind,
            partPath: partPath,
            contentType: contentType,
            nowMs: nowMs
        )
        lock.withLock { $0.stats.diskPublishCount += 1 }
        return entry
    }

    /// Safely unlinks an abandoned `.part` file via Rust `PenMediaDiskCache.abortPart`.
    @discardableResult
    public func abortDiskPart(partPath: String) -> Bool {
        guard let diskCache else { return false }
        let removed = diskCache.abortPart(partPath: partPath)
        if removed {
            lock.withLock { $0.stats.diskAbortCount += 1 }
        }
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
                environmentID: environmentID,
                path: path,
                kind: kind,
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
        if let hit = cachedImage(forKey: l1Key) {
            return hit
        }

        let diskImageCap = diskCache.map { Int(min($0.config().maxImageBytes, UInt64(Int.max))) } ?? 0
        let maxReadBytes = max(self.maxDownloadBytes, diskImageCap)
        let task: Task<GoatCachedImage?, Never> = lock.withLock { state in
            if let hit = cache.object(forKey: l1Key as NSString)?.image {
                state.stats.hitCount += 1
                return Task<GoatCachedImage?, Never> { hit }
            }
            if let existing = state.inFlight[l1Key] {
                state.stats.inFlightJoinCount += 1
                return existing.task
            }
            let generation = state.trimGeneration
            let envGeneration = state.envPurgeGeneration[environmentID] ?? 0
            let flightID = UUID()
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                guard let self else { return nil }
                let fileURL: URL
                if let entry = self.lookupDiskEntry(
                    environmentID: environmentID,
                    path: path,
                    kind: .image,
                    nowMs: nowMs
                ) {
                    fileURL = URL(fileURLWithPath: entry.filePath)
                } else if let reservation = try? self.prepareDiskPart(
                    environmentID: environmentID,
                    path: path,
                    kind: .image
                ) {
                    do {
                        let contentType = try await fetchToPart(reservation.partPath)
                        let normalizedType = contentType.trimmingCharacters(in: .whitespacesAndNewlines)
                        let published: GoatMediaDiskCacheEntry? = self.diskMutationLock.withLock {
                            guard !Task.isCancelled,
                                  self.isEnvGenerationCurrent(environmentID, expected: envGeneration) else {
                                _ = self.abortDiskPart(partPath: reservation.partPath)
                                return nil
                            }
                            do {
                                let entry = try self.publishDiskPart(
                                    environmentID: environmentID,
                                    path: path,
                                    kind: .image,
                                    partPath: reservation.partPath,
                                    contentType: normalizedType.isEmpty ? "application/octet-stream" : normalizedType,
                                    nowMs: nowMs
                                )
                                if entry == nil {
                                    _ = self.abortDiskPart(partPath: reservation.partPath)
                                }
                                return entry
                            } catch {
                                _ = self.abortDiskPart(partPath: reservation.partPath)
                                return nil
                            }
                        }
                        guard let entry = published else {
                            self.clearInFlight(key: l1Key, flightID: flightID)
                            return nil
                        }
                        fileURL = URL(fileURLWithPath: entry.filePath)
                    } catch {
                        _ = self.abortDiskPart(partPath: reservation.partPath)
                        self.clearInFlight(key: l1Key, flightID: flightID)
                        return nil
                    }
                } else {
                    self.clearInFlight(key: l1Key, flightID: flightID)
                    return nil
                }

                guard let data = await Self.fetchBytesOffMainThread(url: fileURL, maxBytes: maxReadBytes, session: .shared),
                      !data.isEmpty else {
                    self.clearInFlight(key: l1Key, flightID: flightID)
                    return nil
                }
                let result = Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
                self.finishInFlight(
                    key: l1Key,
                    flightID: flightID,
                    generation: generation,
                    environmentID: environmentID,
                    envGeneration: envGeneration,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[l1Key] = (id: flightID, task: created)
            state.inFlightEnvByKey[l1Key] = environmentID
            return created
        }

        return await task.value
    }

    /// Evicts all L1 bitmaps, detaches/cancels in-flight tasks, and purges L2 Rust disk entries for `environmentID`.
    /// Serialized with `diskMutationLock` so a concurrent pre-purge publish can never repopulate a purged environment.
    @discardableResult
    public func purgeEnvironment(_ environmentID: String) -> UInt32 {
        diskMutationLock.withLock {
            let tasksToCancel: [Task<GoatCachedImage?, Never>] = lock.withLock { state in
                state.envPurgeGeneration[environmentID, default: 0] &+= 1
                if let keys = state.envKeys.removeValue(forKey: environmentID) {
                    for key in keys {
                        cache.removeObject(forKey: key as NSString)
                    }
                }
                let matchingInFlightKeys = state.inFlightEnvByKey.compactMap { $0.value == environmentID ? $0.key : nil }
                var canceled: [Task<GoatCachedImage?, Never>] = []
                for key in matchingInFlightKeys {
                    state.inFlightEnvByKey.removeValue(forKey: key)
                    if let flight = state.inFlight.removeValue(forKey: key) {
                        canceled.append(flight.task)
                    }
                }
                state.stats.diskPurgeCount += 1
                return canceled
            }
            for task in tasksToCancel {
                task.cancel()
            }
            return (try? diskCache?.purgeEnvironment(environmentID: environmentID)) ?? 0
        }
    }

    /// Delegates TTL expiry, LRU quota enforcement, and orphan `.bin` sweeping to Rust `PenMediaDiskCache.prune`.
    @discardableResult
    public func pruneDiskCache(nowMs: Int64 = GoatImageCache.currentEpochMs()) -> GoatMediaDiskCacheStats? {
        try? diskCache?.prune(nowMs: nowMs)
    }

    /// Returns live non-expired counts and byte totals from Rust `PenMediaDiskCache.stats`.
    public func diskCacheStats(nowMs: Int64 = GoatImageCache.currentEpochMs()) -> GoatMediaDiskCacheStats? {
        try? diskCache?.stats(nowMs: nowMs)
    }

    /// Clears both L1 in-memory bitmaps and L2 Rust disk-cache entries.
    @discardableResult
    public func clearDiskCache() -> UInt32 {
        trimMemory()
        return (try? diskCache?.clear()) ?? 0
    }

    /// Fast header-only dimension probe (reads EXIF orientation & bounds without decoding pixels).
    public static func imagePixelSize(in data: Data) -> CGSize? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else {
            return nil
        }
        return imagePixelSize(from: source)
    }

    private static func imagePixelSize(from source: CGImageSource) -> CGSize? {
        guard let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let widthNumber = props[kCGImagePropertyPixelWidth] as? NSNumber,
              let heightNumber = props[kCGImagePropertyPixelHeight] as? NSNumber else {
            return nil
        }
        let rawWidth = CGFloat(widthNumber.doubleValue)
        let rawHeight = CGFloat(heightNumber.doubleValue)
        guard rawWidth > 0, rawHeight > 0 else { return nil }
        let orientation = (props[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        // EXIF orientations 5..8 rotate 90°/270°, swapping width and height.
        if orientation >= 5 && orientation <= 8 {
            return CGSize(width: rawHeight, height: rawWidth)
        }
        return CGSize(width: rawWidth, height: rawHeight)
    }

    /// Returns `true` when `data` begins with a valid decodable image header (zero pixel decompression).
    public static func hasValidImageHeader(in data: Data) -> Bool {
        imagePixelSize(in: data) != nil
    }

    /// O(1) synchronous L1 cache lookup for zero-flash rendering in SwiftUI `body`. Never decodes.
    public func cachedImage(forKey key: String) -> GoatCachedImage? {
        guard let box = cache.object(forKey: key as NSString) else { return nil }
        lock.withLock { $0.stats.hitCount += 1 }
        return box.image
    }

    /// Evicts a single entry (used before an explicit user retry).
    public func removeCachedImage(forKey key: String) {
        cache.removeObject(forKey: key as NSString)
    }

    /// Evicts all cached decoded bitmaps (wired to UIKit memory warnings and backgrounding).
    /// Increments `trimGeneration` atomically with cache eviction so in-flight decodes started before the trim
    /// never re-populate the cache.
    public func trimMemory() {
        lock.withLock { state in
            state.trimGeneration &+= 1
            state.stats.trimCount += 1
            state.envKeys.removeAll()
            cache.removeAllObjects()
        }
    }

    /// Decodes image bytes off the main thread, deduplicating concurrent requests for the same key.
    public func decode(
        data: Data,
        key: String? = nil,
        maxPixelDimension: Int? = nil
    ) async -> GoatCachedImage? {
        guard !data.isEmpty else { return nil }
        let cacheKey = key ?? Self.dataCacheKey(for: data, maxPixelDimension: maxPixelDimension)
        if let hit = cachedImage(forKey: cacheKey) {
            return hit
        }

        let task: Task<GoatCachedImage?, Never> = lock.withLock { state in
            if let hit = cache.object(forKey: cacheKey as NSString)?.image {
                state.stats.hitCount += 1
                return Task<GoatCachedImage?, Never> { hit }
            }
            if let existing = state.inFlight[cacheKey] {
                state.stats.inFlightJoinCount += 1
                return existing.task
            }
            let generation = state.trimGeneration
            let flightID = UUID()
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                let result = Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
                guard let self else { return result.image }
                self.finishInFlight(
                    key: cacheKey,
                    flightID: flightID,
                    generation: generation,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[cacheKey] = (id: flightID, task: created)
            return created
        }

        return await task.value
    }

    /// Fetches and decodes an image from a local `file://` or remote `http(s)://` URL off the main thread,
    /// deduplicating concurrent requests for the same URL and dimension cap.
    public func load(
        url: URL,
        key: String? = nil,
        maxPixelDimension: Int? = nil,
        session: URLSession = .shared
    ) async -> GoatCachedImage? {
        let cacheKey = key ?? Self.urlCacheKey(for: url, maxPixelDimension: maxPixelDimension)
        if let hit = cachedImage(forKey: cacheKey) {
            return hit
        }

        let maxBytes = self.maxDownloadBytes
        let task: Task<GoatCachedImage?, Never> = lock.withLock { state in
            if let hit = cache.object(forKey: cacheKey as NSString)?.image {
                state.stats.hitCount += 1
                return Task<GoatCachedImage?, Never> { hit }
            }
            if let existing = state.inFlight[cacheKey] {
                state.stats.inFlightJoinCount += 1
                return existing.task
            }
            let generation = state.trimGeneration
            let flightID = UUID()
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                guard let data = await Self.fetchBytesOffMainThread(url: url, maxBytes: maxBytes, session: session),
                      !data.isEmpty else {
                    self?.clearInFlight(key: cacheKey, flightID: flightID)
                    return nil
                }
                let result = Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
                guard let self else { return result.image }
                self.finishInFlight(
                    key: cacheKey,
                    flightID: flightID,
                    generation: generation,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[cacheKey] = (id: flightID, task: created)
            return created
        }

        return await task.value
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
        environmentID: String? = nil,
        envGeneration: UInt64 = 0,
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
            if wasOffMainThread {
                state.stats.decodedOffMainThreadCount += 1
            }
            let envMatches = environmentID.map { (state.envPurgeGeneration[$0] ?? 0) == envGeneration } ?? true
            if state.trimGeneration == generation, envMatches, image.costBytes <= totalCostLimit {
                cache.setObject(GoatCachedImageBox(image), forKey: key as NSString, cost: image.costBytes)
                if let environmentID {
                    state.envKeys[environmentID, default: []].insert(key)
                }
            }
        }
    }

    private static func fetchBytesOffMainThread(
        url: URL,
        maxBytes: Int,
        session: URLSession
    ) async -> Data? {
        if url.isFileURL {
            if let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize, size > maxBytes {
                return nil
            }
            guard let data = try? Data(contentsOf: url, options: .mappedIfSafe),
                  data.count <= maxBytes else {
                return nil
            }
            return data
        }
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" else {
            return nil
        }
        do {
            let (data, response) = try await session.data(from: url)
            if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
                return nil
            }
            guard !data.isEmpty, data.count <= maxBytes else { return nil }
            return data
        } catch {
            return nil
        }
    }

    /// Synchronous off-main-thread ImageIO decompression (applies EXIF orientation and optional downsampling).
    private static func decodeSync(
        data: Data,
        maxPixelDimension: Int?
    ) -> (image: GoatCachedImage?, offMainThread: Bool) {
        let offMain = !Thread.isMainThread
        if let cgImage = decodeCGImage(from: data, maxPixelDimension: maxPixelDimension) {
            let size = CGSize(width: cgImage.width, height: cgImage.height)
            guard size.width > 0, size.height > 0 else { return (nil, offMain) }
            let cost = max(1, cgImage.width * cgImage.height * 4)
            #if canImport(UIKit)
            let platform = UIImage(cgImage: cgImage, scale: 1, orientation: .up)
            #elseif canImport(AppKit)
            let platform = NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
            #endif
            return (GoatCachedImage(platformImage: platform, pixelSize: size, costBytes: cost), offMain)
        }
        #if canImport(UIKit)
        if let fallback = UIImage(data: data), fallback.size.width > 0, fallback.size.height > 0 {
            let prepared = fallback.preparingForDisplay() ?? fallback
            let pixelSize = CGSize(
                width: prepared.size.width * prepared.scale,
                height: prepared.size.height * prepared.scale
            )
            return (GoatCachedImage(platformImage: prepared, pixelSize: pixelSize), offMain)
        }
        #elseif canImport(AppKit)
        if let fallback = NSImage(data: data), fallback.size.width > 0, fallback.size.height > 0 {
            return (GoatCachedImage(platformImage: fallback, pixelSize: fallback.size), offMain)
        }
        #endif
        return (nil, offMain)
    }

    private static func decodeCGImage(from data: Data, maxPixelDimension: Int?) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(
            data as CFData,
            [kCGImageSourceShouldCache: false] as CFDictionary
        ) else {
            return nil
        }
        let naturalSize = imagePixelSize(from: source)
        let naturalMax = naturalSize.map { Int(ceil(max($0.width, $0.height))) }
        let targetMax: Int?
        if let requested = maxPixelDimension, requested > 0 {
            if let naturalMax, naturalMax > 0 {
                targetMax = min(requested, naturalMax)
            } else {
                targetMax = requested
            }
        } else {
            targetMax = naturalMax
        }
        if let targetMax, targetMax > 0 {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: targetMax,
            ]
            if let thumb = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) {
                return thumb
            }
        }
        let fullOptions: [CFString: Any] = [
            kCGImageSourceShouldCacheImmediately: true,
        ]
        return CGImageSourceCreateImageAtIndex(source, 0, fullOptions as CFDictionary)
    }
}
