import AVFoundation
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import Observation
import UniformTypeIdentifiers
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

// AVAssetImageGenerator supports cancelling outstanding asynchronous requests from another thread.
private final class CancellableVideoImageGenerator: @unchecked Sendable {
    let generator: AVAssetImageGenerator

    init(url: URL, maximumSize: CGSize) {
        generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = maximumSize
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = CMTime(seconds: 0.5, preferredTimescale: 600)
    }
}

private final class CGImageBox: NSObject {
    let image: CGImage
    init(_ image: CGImage) { self.image = image }
}

/// Bounded L1 memory + L2 disk JPEG cache for extracted video first-frame posters.
public final class FileVideoPosterCache: @unchecked Sendable {
    public static let shared = FileVideoPosterCache()
    public static let defaultMaxDiskBytes = 20 * 1024 * 1024

    private let memory = NSCache<NSString, CGImageBox>()
    private let lock = NSLock()
    private var inFlight: [String: Task<CGImage?, Never>] = [:]
    private let diskDirectory: URL?
    private let maxDiskBytes: Int
    #if canImport(UIKit) && !os(macOS)
    private var memoryObserver: (any NSObjectProtocol)?
    #endif

    public init(
        countLimit: Int = 64,
        totalCostLimit: Int = 24 * 1024 * 1024,
        diskDirectory: URL? = FileVideoPosterCache.defaultDiskDirectory(),
        maxDiskBytes: Int = defaultMaxDiskBytes
    ) {
        self.memory.countLimit = max(1, countLimit)
        self.memory.totalCostLimit = max(1, totalCostLimit)
        self.memory.name = "si.goat.goat2.video-poster-cache"
        self.diskDirectory = diskDirectory
        self.maxDiskBytes = max(1, maxDiskBytes)
        #if canImport(UIKit) && !os(macOS)
        self.memoryObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.trimMemory()
        }
        #endif
    }

    deinit {
        #if canImport(UIKit) && !os(macOS)
        if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
        #endif
    }

    public static func defaultDiskDirectory() -> URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("goat-video-posters", isDirectory: true)
    }

    public static func cacheKey(for url: URL, maximumSize: CGSize) -> String {
        let raw = "\(url.absoluteString)|\(Int(maximumSize.width))x\(Int(maximumSize.height))"
        let digest = SHA256.hash(data: Data(raw.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    public func cachedImage(forKey key: String) -> CGImage? {
        memory.object(forKey: key as NSString)?.image
    }

    public func trimMemory() {
        memory.removeAllObjects()
    }

    public func poster(for url: URL, maximumSize: CGSize) async -> CGImage? {
        let key = Self.cacheKey(for: url, maximumSize: maximumSize)
        if let hit = cachedImage(forKey: key) {
            return hit
        }

        let task: Task<CGImage?, Never> = lock.withLock {
            if let hit = memory.object(forKey: key as NSString)?.image {
                return Task<CGImage?, Never> { hit }
            }
            if let existing = inFlight[key] {
                return existing
            }
            let diskDir = self.diskDirectory
            let diskCap = self.maxDiskBytes
            let created = Task.detached(priority: .userInitiated) { [weak self] () -> CGImage? in
                // 1. Check L2 disk poster cache first.
                if let diskDir, let diskImage = Self.readDiskPoster(directory: diskDir, key: key) {
                    self?.storeMemory(diskImage, forKey: key)
                    self?.clearInFlight(key: key)
                    return diskImage
                }
                guard !Task.isCancelled else {
                    self?.clearInFlight(key: key)
                    return nil
                }
                // 2. Extract first frame off the main thread with bounded `maximumSize`.
                let generator = CancellableVideoImageGenerator(url: url, maximumSize: maximumSize)
                let extracted: CGImage?
                do {
                    let result = try await withTaskCancellationHandler {
                        try await generator.generator.image(at: .zero)
                    } onCancel: {
                        generator.generator.cancelAllCGImageGeneration()
                    }
                    extracted = result.image
                } catch {
                    extracted = nil
                }
                guard let image = extracted else {
                    self?.clearInFlight(key: key)
                    return nil
                }
                self?.storeMemory(image, forKey: key)
                if let diskDir {
                    Self.writeDiskPoster(image, directory: diskDir, key: key, maxBytes: diskCap)
                }
                self?.clearInFlight(key: key)
                return image
            }
            inFlight[key] = created
            return created
        }

        return await task.value
    }

    private func storeMemory(_ image: CGImage, forKey key: String) {
        let cost = max(1, image.width * image.height * 4)
        memory.setObject(CGImageBox(image), forKey: key as NSString, cost: cost)
    }

    private func clearInFlight(key: String) {
        lock.withLock { _ = inFlight.removeValue(forKey: key) }
    }

    private static func diskURL(directory: URL, key: String) -> URL {
        directory.appendingPathComponent("\(key).jpg")
    }

    private static func readDiskPoster(directory: URL, key: String) -> CGImage? {
        let url = diskURL(directory: directory, key: key)
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe), !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else {
            return nil
        }
        return CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
    }

    private static func writeDiskPoster(_ image: CGImage, directory: URL, key: String, maxBytes: Int) {
        let fm = FileManager.default
        try? fm.createDirectory(at: directory, withIntermediateDirectories: true)
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil) else {
            return
        }
        CGImageDestinationAddImage(dest, image, [kCGImageDestinationLossyCompressionQuality: 0.82] as CFDictionary)
        guard CGImageDestinationFinalize(dest), data.length > 0 else { return }
        let fileURL = diskURL(directory: directory, key: key)
        try? (data as Data).write(to: fileURL, options: .atomic)
        pruneDiskIfNeeded(directory: directory, maxBytes: maxBytes)
    }

    private static func pruneDiskIfNeeded(directory: URL, maxBytes: Int) {
        let fm = FileManager.default
        guard let urls = try? fm.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return }
        var entries: [(url: URL, size: Int, date: Date)] = []
        var total = 0
        for url in urls {
            let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
            let size = values?.fileSize ?? 0
            let date = values?.contentModificationDate ?? .distantPast
            entries.append((url: url, size: size, date: date))
            total += size
        }
        guard total > maxBytes else { return }
        for entry in entries.sorted(by: { $0.date < $1.date }) {
            try? fm.removeItem(at: entry.url)
            total -= entry.size
            if total <= maxBytes { break }
        }
    }
}

/// Loads the first displayed frame without starting the player, using bounded `AVAssetImageGenerator.maximumSize`
/// and shared L1/L2 `FileVideoPosterCache`.
@Observable
@MainActor
final class FileVideoPoster {
    static let defaultMaximumSize = CGSize(width: 960, height: 960)

    private(set) var image: CGImage?
    private let cache: FileVideoPosterCache
    private let maximumSize: CGSize
    private var generation = 0

    init(
        cache: FileVideoPosterCache = .shared,
        maximumSize: CGSize = FileVideoPoster.defaultMaximumSize
    ) {
        self.cache = cache
        self.maximumSize = maximumSize
    }

    var aspectRatio: Double {
        guard let image, image.height > 0 else { return 16.0 / 9.0 }
        return FileVideoPlaybackController.clampVideoAspectRatio(Double(image.width) / Double(image.height))
    }

    func load(resolveURL: () async throws -> URL) async {
        generation += 1
        let current = generation
        do {
            let url = try await resolveURL()
            try Task.checkCancellation()
            let key = FileVideoPosterCache.cacheKey(for: url, maximumSize: maximumSize)
            if let hit = cache.cachedImage(forKey: key) {
                guard current == generation else { return }
                image = hit
                return
            }
            image = nil
            let extracted = await cache.poster(for: url, maximumSize: maximumSize)
            guard current == generation, !Task.isCancelled else { return }
            image = extracted
        } catch {
            // The play action still resolves the URL independently and exposes playback errors.
        }
    }
}
