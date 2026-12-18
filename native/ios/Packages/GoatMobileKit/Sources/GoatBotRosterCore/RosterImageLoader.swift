#if canImport(UIKit)
import ImageIO
import UIKit

/// Loads a bot photo for the roster: only a file in this app's own caches, tmp, documents or application
/// support folders (any size, as React Native's Image took it), or a raster `data:image/` URI under 2 MB.
/// Checking, base64 decoding and image decoding all run off the main thread, and the decoded image is
/// downsampled to the avatar's pixels (bounded for any aspect ratio). Anything else fails, and the row draws
/// its face instead.
final class RosterImageLoader {
  static let shared = RosterImageLoader()
  static let maxBytes = 2 * 1024 * 1024
  /// The longest decoded side, whatever the photo's aspect ratio.
  static let maxDecodedSide = 2048
  private static let rasterTypes: Set<String> = ["png", "jpeg", "jpg", "webp", "gif", "heic"]

  private let queue = DispatchQueue(label: "si.goat.bot-roster.images", qos: .userInitiated)
  private let cache = NSCache<NSString, UIImage>()
  private let allowedRoots: [String]

  init(allowedRoots: [String]? = nil) {
    cache.countLimit = 64
    if let allowedRoots {
      self.allowedRoots = allowedRoots
    } else {
      let fm = FileManager.default
      let dirs: [FileManager.SearchPathDirectory] = [.cachesDirectory, .documentDirectory, .applicationSupportDirectory]
      var roots = dirs.compactMap { fm.urls(for: $0, in: .userDomainMask).first?.standardizedFileURL.path }
      roots.append(URL(fileURLWithPath: NSTemporaryDirectory()).standardizedFileURL.path)
      self.allowedRoots = roots
    }
  }

  enum Source: Equatable {
    case file(URL)
    case data(Data)
  }

  /// What a URI may load from; nil refuses it.
  func source(for uri: String) -> Source? {
    if uri.hasPrefix("file://") {
      guard let url = URL(string: uri), url.isFileURL else { return nil }
      let path = url.standardizedFileURL.resolvingSymlinksInPath().path
      guard !url.pathComponents.contains(".."), allowedRoots.contains(where: { root in
        let resolvedRoot = URL(fileURLWithPath: root).resolvingSymlinksInPath().path
        return path.hasPrefix(resolvedRoot + "/")
      }) else { return nil }
      return .file(URL(fileURLWithPath: path))
    }
    if uri.hasPrefix("data:image/") {
      guard let comma = uri.firstIndex(of: ",") else { return nil }
      let header = uri[uri.index(uri.startIndex, offsetBy: 11)..<comma]
      let parts = header.split(separator: ";")
      guard let type = parts.first, Self.rasterTypes.contains(String(type).lowercased()),
            parts.contains("base64") else { return nil }
      let payload = uri[uri.index(after: comma)...]
      guard payload.utf8.count <= Self.maxBytes * 4 / 3 + 4,
            let data = Data(base64Encoded: String(payload), options: .ignoreUnknownCharacters),
            data.count <= Self.maxBytes else { return nil }
      return .data(data)
    }
    return nil
  }

  func cached(uri: String, pixelSize: Int) -> UIImage? {
    cache.object(forKey: "\(pixelSize)|\(uri)" as NSString)
  }

  /// Calls back on the main queue with the image, or nil when the URI is refused or does not decode.
  func load(uri: String, pixelSize: Int, completion: @escaping (UIImage?) -> Void) {
    let key = "\(pixelSize)|\(uri)" as NSString
    if let hit = cache.object(forKey: key) {
      completion(hit)
      return
    }
    queue.async { [cache, self] in
      let image = self.source(for: uri).flatMap { Self.decode($0, pixelSize: pixelSize) }
      if let image { cache.setObject(image, forKey: key) }
      DispatchQueue.main.async { completion(image) }
    }
  }

  static func decode(_ source: Source, pixelSize: Int) -> UIImage? {
    let imageSource: CGImageSource?
    switch source {
    case let .file(url):
      imageSource = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)
    case let .data(data):
      imageSource = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    }
    guard let imageSource, CGImageSourceGetCount(imageSource) > 0 else { return nil }
    // The avatar fills its square (cover), so its shorter side needs pixelSize; the longer side follows the
    // aspect ratio, capped so an extreme panorama cannot decode into a huge bitmap.
    var longest = max(1, pixelSize)
    if let properties = CGImageSourceCopyPropertiesAtIndex(imageSource, 0, nil) as? [CFString: Any],
       let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue,
       let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue,
       width > 0, height > 0 {
      let ratio = max(width, height) / min(width, height)
      longest = min(maxDecodedSide, Int(ceil(Double(max(1, pixelSize)) * ratio)))
    }
    let options: [CFString: Any] = [
      kCGImageSourceCreateThumbnailFromImageAlways: true,
      kCGImageSourceCreateThumbnailWithTransform: true,
      kCGImageSourceShouldCacheImmediately: true,
      kCGImageSourceThumbnailMaxPixelSize: longest,
    ]
    guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(imageSource, 0, options as CFDictionary) else {
      return nil
    }
    return UIImage(cgImage: thumbnail)
  }
}
#endif
