import ImageIO
import UIKit

/// Loads a bot photo for the roster: only a file in this app's own caches, tmp, documents or application
/// support folders, or a raster `data:image/` URI under 2 MB; decoded and downsampled to the avatar's pixel
/// size off the main thread. Anything else fails, and the row draws its face instead.
final class RosterImageLoader {
  static let shared = RosterImageLoader()
  static let maxBytes = 2 * 1024 * 1024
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
    guard let source = source(for: uri) else {
      completion(nil)
      return
    }
    queue.async { [cache] in
      let image = Self.decode(source, pixelSize: pixelSize)
      if let image { cache.setObject(image, forKey: key) }
      DispatchQueue.main.async { completion(image) }
    }
  }

  static func decode(_ source: Source, pixelSize: Int) -> UIImage? {
    let imageSource: CGImageSource?
    switch source {
    case let .file(url):
      guard let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber,
            size.intValue <= maxBytes else { return nil }
      imageSource = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary)
    case let .data(data):
      imageSource = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    }
    guard let imageSource, CGImageSourceGetCount(imageSource) > 0 else { return nil }
    let options: [CFString: Any] = [
      kCGImageSourceCreateThumbnailFromImageAlways: true,
      kCGImageSourceCreateThumbnailWithTransform: true,
      kCGImageSourceShouldCacheImmediately: true,
      kCGImageSourceThumbnailMaxPixelSize: max(1, pixelSize),
    ]
    guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(imageSource, 0, options as CFDictionary) else {
      return nil
    }
    return UIImage(cgImage: thumbnail)
  }
}
