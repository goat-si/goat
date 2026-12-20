import CryptoKit
import Foundation
import ImageIO
import os
import SwiftUI
#if canImport(UIKit)
import UIKit
public typealias GoatPlatformImage = UIImage
#elseif canImport(AppKit)
import AppKit
public typealias GoatPlatformImage = NSImage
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

/// Shared, memory-bounded 120Hz image cache performing all image I/O and ImageIO bitmap decompression
/// off the main thread, with in-flight request deduplication and explicit `trimMemory()` hooks.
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
    }

    private struct LockState {
        var inFlight: [String: Task<GoatCachedImage?, Never>] = [:]
        var trimGeneration: UInt64 = 0
        var stats = Stats()
    }

    private let cache = NSCache<NSString, GoatCachedImageBox>()
    private let lock = OSAllocatedUnfairLock(initialState: LockState())
    public let countLimit: Int
    public let totalCostLimit: Int
    private let maxDownloadBytes: Int

    public init(
        countLimit: Int = defaultCountLimit,
        totalCostLimit: Int = defaultTotalCostLimit,
        maxDownloadBytes: Int = defaultMaxDownloadBytes
    ) {
        let clampedCount = max(1, countLimit)
        let clampedCost = max(1, totalCostLimit)
        self.countLimit = clampedCount
        self.totalCostLimit = clampedCost
        self.maxDownloadBytes = max(1, maxDownloadBytes)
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
    /// Increments `trimGeneration` so in-flight decodes started before the trim do not re-populate the cache.
    public func trimMemory() {
        cache.removeAllObjects()
        lock.withLock { state in
            state.trimGeneration &+= 1
            state.stats.trimCount += 1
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
                return existing
            }
            let generation = state.trimGeneration
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                let result = Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
                guard let self else { return result.image }
                self.finishInFlight(
                    key: cacheKey,
                    generation: generation,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[cacheKey] = created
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
                return existing
            }
            let generation = state.trimGeneration
            state.stats.missCount += 1
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> GoatCachedImage? in
                guard let data = await Self.fetchBytesOffMainThread(url: url, maxBytes: maxBytes, session: session),
                      !data.isEmpty else {
                    self?.clearInFlight(key: cacheKey)
                    return nil
                }
                let result = Self.decodeSync(data: data, maxPixelDimension: maxPixelDimension)
                guard let self else { return result.image }
                self.finishInFlight(
                    key: cacheKey,
                    generation: generation,
                    image: result.image,
                    wasOffMainThread: result.offMainThread
                )
                return result.image
            }
            state.inFlight[cacheKey] = created
            return created
        }

        return await task.value
    }

    private func clearInFlight(key: String) {
        lock.withLock { state in
            _ = state.inFlight.removeValue(forKey: key)
        }
    }

    private func finishInFlight(
        key: String,
        generation: UInt64,
        image: GoatCachedImage?,
        wasOffMainThread: Bool
    ) {
        let shouldStore: Bool = lock.withLock { state in
            _ = state.inFlight.removeValue(forKey: key)
            guard image != nil else { return false }
            state.stats.decodeCount += 1
            if wasOffMainThread {
                state.stats.decodedOffMainThreadCount += 1
            }
            return state.trimGeneration == generation
        }
        if shouldStore, let image, image.costBytes <= totalCostLimit {
            cache.setObject(GoatCachedImageBox(image), forKey: key as NSString, cost: image.costBytes)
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
