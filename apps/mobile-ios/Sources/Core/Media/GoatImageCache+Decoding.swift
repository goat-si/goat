import Foundation
import ImageIO
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Off-main-thread ImageIO header probing, byte fetching, and downsampled bitmap decompression
/// helpers for `GoatImageCache`.
extension GoatImageCache {
    /// Fast header-only dimension probe (reads EXIF orientation & bounds without decoding pixels).
    public static func imagePixelSize(in data: Data) -> CGSize? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else {
            return nil
        }
        return imagePixelSize(from: source)
    }

    static func imagePixelSize(from source: CGImageSource) -> CGSize? {
        guard let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let widthNumber = props[kCGImagePropertyPixelWidth] as? NSNumber,
              let heightNumber = props[kCGImagePropertyPixelHeight] as? NSNumber else {
            return nil
        }
        let rawWidth = CGFloat(widthNumber.doubleValue)
        let rawHeight = CGFloat(heightNumber.doubleValue)
        guard rawWidth > 0, rawHeight > 0, rawWidth.isFinite, rawHeight.isFinite else { return nil }
        let orientation = (props[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        // EXIF orientations 5..8 rotate 90°/270°, swapping width and height.
        if (5...8).contains(orientation) {
            return CGSize(width: rawHeight, height: rawWidth)
        }
        return CGSize(width: rawWidth, height: rawHeight)
    }

    /// Returns `true` when `data` begins with a valid decodable image header (zero pixel decompression).
    public static func hasValidImageHeader(in data: Data) -> Bool {
        imagePixelSize(in: data) != nil
    }

    static func fetchBytesOffMainThread(url: URL, maxBytes: Int, session: URLSession) async -> Data? {
        if url.isFileURL {
            if let size = (try? url.resourceValues(forKeys: [.fileSizeKey]))?.fileSize, size > maxBytes {
                return nil
            }
            guard let data = try? Data(contentsOf: url, options: .mappedIfSafe), data.count <= maxBytes else {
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
    static func decodeSync(
        data: Data,
        maxPixelDimension: Int?
    ) -> (image: GoatCachedImage?, offMainThread: Bool) {
        let offMain = !Thread.isMainThread
        if let cgImage = decodeCGImage(from: data, maxPixelDimension: maxPixelDimension) {
            let size = CGSize(width: cgImage.width, height: cgImage.height)
            guard size.width > 0, size.height > 0 else { return (nil, offMain) }
            let animation = GoatImageAnimation(gifData: data, maxPixelDimension: max(cgImage.width, cgImage.height))
            // An animation keeps its file and decodes one frame at a time.
            let cost = max(1, cgImage.width * cgImage.height * 4) + (animation == nil ? 0 : data.count)
            #if canImport(UIKit)
            let platform = UIImage(cgImage: cgImage, scale: 1, orientation: .up)
            #elseif canImport(AppKit)
            let platform = NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
            #endif
            return (GoatCachedImage(platformImage: platform, pixelSize: size, costBytes: cost, animation: animation), offMain)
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
        let naturalMax = imagePixelSize(from: source).map { Int(saturating: ceil(max($0.width, $0.height))) }
        let targetMax: Int?
        if let requested = maxPixelDimension, requested > 0 {
            targetMax = (naturalMax.map { $0 > 0 ? min(requested, $0) : requested }) ?? requested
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
        return CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
    }
}

/// The frames of an animated GIF. Only the timing is read up front: a frame's pixels are decoded when it is asked for,
/// so a long GIF never holds all of its frames in memory.
public final class GoatImageAnimation: @unchecked Sendable {
    /// Seconds each frame stays on screen.
    public let frameDurations: [TimeInterval]
    /// How often the animation plays, or 0 for forever.
    public let loopCount: Int
    public let duration: TimeInterval
    public var frameCount: Int { frameDurations.count }

    private let source: CGImageSource
    private let maxPixelDimension: Int
    private let lock = NSLock()

    init?(gifData data: Data, maxPixelDimension: Int) {
        guard data.starts(with: Data("GIF8".utf8)),
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else {
            return nil
        }
        let count = CGImageSourceGetCount(source)
        guard count > 1 else { return nil }
        self.source = source
        self.maxPixelDimension = max(1, maxPixelDimension)
        frameDurations = (0..<count).map { Self.frameDuration(source, index: $0) }
        duration = frameDurations.reduce(0, +)
        let properties = CGImageSourceCopyProperties(source, nil) as? [CFString: Any]
        let gif = properties?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
        // A GIF without a loop count plays once.
        loopCount = max(0, (gif?[kCGImagePropertyGIFLoopCount] as? NSNumber)?.intValue ?? 1)
    }

    /// The frame to show `elapsed` seconds after the start, and when it ends, in seconds after the start. A finished
    /// animation stays on its last frame, which has no end.
    public func position(at elapsed: TimeInterval) -> (index: Int, end: TimeInterval?) {
        let elapsed = max(0, elapsed)
        let loop = (elapsed / duration).rounded(.down)
        if loopCount > 0, loop >= Double(loopCount) { return (frameCount - 1, nil) }
        var end = loop * duration
        for (index, frameDuration) in frameDurations.enumerated() {
            end += frameDuration
            if elapsed < end { return (index, end) }
        }
        return (frameCount - 1, end)
    }

    /// Decodes one complete frame at the size of the cached still. Call it off the main thread.
    public func frame(at index: Int) -> CGImage? {
        guard frameDurations.indices.contains(index) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelDimension,
        ]
        return lock.withLock { CGImageSourceCreateThumbnailAtIndex(source, index, options as CFDictionary) }
    }

    /// Browsers show a frame of 10 ms or less for 100 ms, and GIFs are made to look right there.
    private static func frameDuration(_ source: CGImageSource, index: Int) -> TimeInterval {
        let properties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
        let gif = properties?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
        let delay = (gif?[kCGImagePropertyGIFUnclampedDelayTime] as? NSNumber)?.doubleValue
            ?? (gif?[kCGImagePropertyGIFDelayTime] as? NSNumber)?.doubleValue ?? 0
        return delay > 0.0101 ? delay : 0.1
    }
}
