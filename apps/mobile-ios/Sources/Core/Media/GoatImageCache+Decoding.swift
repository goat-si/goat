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
        guard rawWidth > 0, rawHeight > 0 else { return nil }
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
        let naturalMax = imagePixelSize(from: source).map { Int(ceil(max($0.width, $0.height))) }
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
