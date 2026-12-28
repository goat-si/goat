import Foundation
import SwiftUI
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
    func preparePartPath(environmentID: String, path: String, kind: GoatMediaCacheKind) throws -> GoatMediaDiskCacheReservation
    func publishPart(
        environmentID: String,
        path: String,
        kind: GoatMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Int64
    ) throws -> GoatMediaDiskCacheEntry
    func lookup(environmentID: String, path: String, kind: GoatMediaCacheKind, nowMs: Int64) throws -> GoatMediaDiskCacheEntry?
    func abortPart(partPath: String) -> Bool
    func purgeEnvironment(environmentID: String) throws -> UInt32
    func prune(nowMs: Int64) throws -> GoatMediaDiskCacheStats
    func stats(nowMs: Int64) throws -> GoatMediaDiskCacheStats
    func clear() throws -> UInt32
}

/// Immutable decoded bitmap + natural dimensions stored in `GoatImageCache`.
public struct GoatCachedImage: @unchecked Sendable {
    /// The image, or the first frame of an animated one.
    public let platformImage: GoatPlatformImage
    public let pixelSize: CGSize
    public let costBytes: Int
    /// The frames of an animated GIF, or nil for a still image.
    public let animation: GoatImageAnimation?

    public init(platformImage: GoatPlatformImage, pixelSize: CGSize, costBytes: Int? = nil, animation: GoatImageAnimation? = nil) {
        self.platformImage = platformImage
        self.pixelSize = pixelSize
        self.animation = animation
        let computedCost = max(1, Int(saturating: max(1, pixelSize.width) * max(1, pixelSize.height) * 4))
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
