import CryptoKit
import Foundation

/// One image a tool result shows. The host keeps a screenshot as a thread blob and leaves an `attachmentId` block, or, when
/// it can serve the file the tool viewed, leaves only its `viewedImagePath` (`crates/goat2-host-ports/src/core/tool_images.rs`).
enum ThreadToolImage: Identifiable, Equatable, Sendable {
    case attachment(ThreadScreenCellImage)
    case inline(id: String, mimeType: String, data: Data)
    case workspace(path: String)

    var id: String {
        switch self {
        case .attachment(let image): image.attachmentID
        case .inline(let id, _, _): id
        case .workspace(let path): "path:" + path
        }
    }

    init(_ output: ThreadWorkItemOutputImage) {
        switch output {
        case .base64(let id, let mimeType, let data): self = .inline(id: id, mimeType: mimeType, data: data)
        case .attachment(let image): self = .attachment(image)
        }
    }

    var outputImage: ThreadWorkItemOutputImage? {
        switch self {
        case .attachment(let image): .attachment(image)
        case .inline(let id, let mimeType, let data): .base64(id: id, mimeType: mimeType, data: data)
        case .workspace: nil
        }
    }

    /// The images of one work row, each once. A call that failed or still runs names no file worth loading
    /// (RN `workEntryViewedImagePath`, `client-runtime/src/work-log/presentation.ts:531-537`).
    static func merged(_ lists: [[ThreadToolImage]], drawsPaths: Bool) -> [ThreadToolImage] {
        var seen = Set<String>()
        return lists.joined().filter { image in
            if case .workspace = image, !drawsPaths { return false }
            return seen.insert(image.id).inserted
        }
    }
}

/// A tool output split into its images and the text left to print.
struct ThreadToolOutput: Equatable, Sendable {
    let images: [ThreadToolImage]
    let text: String?
}

enum ThreadToolImageParser {
    /// `MAX_TOOL_OUTPUT_IMAGES_PER_ITEM` and `MAX_TOOL_OUTPUT_IMAGE_BYTES` of the host.
    static let maxImages = 8
    static let maxImageBytes = 10 * 1024 * 1024
    static let maxInlineBase64Length = (maxImageBytes + 2) / 3 * 4
    private static let pathKeys = ["viewedImagePath", "viewed_image_path"]

    /// The path a tool says it viewed, when it names an image file the workspace could serve.
    static func viewedImagePath(_ object: [String: Any]) -> String? {
        for key in pathKeys {
            guard let raw = object[key] as? String else { continue }
            return cleanPath(raw)
        }
        return nil
    }

    private static func cleanPath(_ raw: String?) -> String? {
        guard let path = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !path.isEmpty, path.utf8.count <= 4096,
              !path.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
              !path.contains("://"), ThreadMediaKind(path: path) == .image else { return nil }
        return path
    }

    /// Splits an output value (a block list, `{content: [...]}` or one block) into its images and the rest.
    /// Nil when it names no image, so the output is shown as before.
    static func split(_ raw: Any?, itemViewedImagePath: String? = nil) -> (images: [ThreadToolImage], remainder: Any?)? {
        let object = raw as? [String: Any]
        let content = object?["content"] as? [Any]
        let blocks: [Any]
        if let list = raw as? [Any] {
            blocks = list
        } else if let content {
            blocks = content
        } else if let object, isImageBlock(object) {
            blocks = [object]
        } else {
            blocks = []
        }
        var images: [ThreadToolImage] = []
        var seen = Set<String>()
        func keep(_ image: ThreadToolImage) {
            if images.count < maxImages, seen.insert(image.id).inserted { images.append(image) }
        }
        var rest: [Any] = []
        for (position, block) in blocks.enumerated() {
            guard let dict = block as? [String: Any] else { rest.append(block); continue }
            if isImageBlock(dict) {
                if let image = image(in: dict, at: position) {
                    keep(image)
                } else {
                    // A refused or omitted payload is named, never printed.
                    rest.append(["type": "text", "text": "[image]"])
                }
            } else if let path = viewedImagePath(dict) {
                keep(.workspace(path: path))
                let other = dict.filter { !pathKeys.contains($0.key) }
                if !other.isEmpty { rest.append(other) }
            } else {
                rest.append(dict)
            }
        }
        // The top-level path repeats a block's image when the host kept the bytes because it cannot serve the file.
        if images.isEmpty, let path = object.flatMap(viewedImagePath) ?? cleanPath(itemViewedImagePath) {
            keep(.workspace(path: path))
        }
        guard !images.isEmpty else { return nil }
        let remainder: Any?
        if raw is [Any] {
            remainder = rest.isEmpty ? nil : rest
        } else if let object {
            if content == nil, isImageBlock(object) {
                remainder = nil
            } else {
                var other = object.filter { !pathKeys.contains($0.key) }
                if content != nil { other["content"] = rest.isEmpty ? nil : rest }
                remainder = other.keys.allSatisfy({ $0 == "isError" || $0 == "is_error" }) ? nil : other
            }
        } else {
            remainder = raw
        }
        return (images, remainder)
    }

    static func output(_ raw: Any?, itemViewedImagePath: String? = nil) -> ThreadToolOutput? {
        guard let parts = split(raw, itemViewedImagePath: itemViewedImagePath) else { return nil }
        return ThreadToolOutput(images: parts.images, text: text(parts.remainder))
    }

    private static func isImageBlock(_ block: [String: Any]) -> Bool {
        switch block["type"] as? String {
        case "image", "inputImage", "image_omitted": true
        default: false
        }
    }

    private static func image(in block: [String: Any], at position: Int) -> ThreadToolImage? {
        if let id = (block["attachmentId"] as? String)?.feedTrimmedNonEmpty, id.utf8.count <= 128,
           id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "_" || $0 == "-") }) {
            return .attachment(ThreadScreenCellImage(
                attachmentID: id, mimeType: (block["mimeType"] as? String)?.lowercased() ?? "image/png",
                byteLen: (block["sizeBytes"] as? NSNumber)?.intValue
            ))
        }
        if let inline = inlineImage(block, at: position) { return inline }
        return viewedImagePath(block).map { .workspace(path: $0) }
    }

    /// Bytes still in the block (a host that did not keep them), decoded within the host's bound.
    private static func inlineImage(_ block: [String: Any], at position: Int) -> ThreadToolImage? {
        var mimeType = block["mimeType"] as? String
        var payload = block["data"] as? String
        if let source = block["source"] as? [String: Any] {
            guard source["type"] as? String == "base64" else { return nil }
            mimeType = source["media_type"] as? String
            payload = source["data"] as? String
        } else if let url = block["imageUrl"] as? String, url.hasPrefix("data:"), let comma = url.range(of: ";base64,") {
            mimeType = String(url[url.index(url.startIndex, offsetBy: 5)..<comma.lowerBound])
            payload = String(url[comma.upperBound...])
        }
        guard let mimeType = mimeType?.lowercased(),
              ["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"].contains(mimeType),
              let payload, !payload.isEmpty, payload.utf8.count <= maxInlineBase64Length,
              let data = Data(base64Encoded: payload), !data.isEmpty
        else { return nil }
        let digest = SHA256.hash(data: data).prefix(12).map { String(format: "%02x", $0) }.joined()
        return .inline(id: "inline-\(position)-\(digest)", mimeType: mimeType, data: data)
    }

    /// Text blocks as their text; anything else as the JSON it is.
    private static func text(_ value: Any?) -> String? {
        guard let value else { return nil }
        if let string = value as? String { return string.feedTrimmedNonEmpty }
        var blocks = value as? [Any]
        if let object = value as? [String: Any], Set(object.keys).subtracting(["isError", "is_error"]) == ["content"] {
            blocks = object["content"] as? [Any]
        }
        if let blocks {
            let texts = blocks.compactMap { block -> String? in
                if let string = block as? String { return string }
                guard let dict = block as? [String: Any], dict["type"] as? String == "text" else { return nil }
                return dict["text"] as? String
            }
            if texts.count == blocks.count { return texts.joined(separator: "\n").feedTrimmedNonEmpty }
        }
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.prettyPrinted, .sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    // MARK: - The feed's kept output

    private final class Box {
        let value: ThreadToolOutput?
        init(_ value: ThreadToolOutput?) { self.value = value }
    }

    @MainActor private static let parsed: NSCache<NSString, Box> = {
        let cache = NSCache<NSString, Box>()
        cache.countLimit = 128
        return cache
    }()

    /// The images in an activity's `detail`, which is the call's output as JSON. Parsed once per distinct value.
    @MainActor static func output(detailText: String?) -> ThreadToolOutput? {
        guard let detailText, detailText.hasPrefix("{") || detailText.hasPrefix("["),
              detailText.contains("\"image") || detailText.contains("inputImage") || detailText.contains("viewedImagePath")
                || detailText.contains("viewed_image_path") else { return nil }
        if let hit = parsed.object(forKey: detailText as NSString) { return hit.value }
        let value = (try? JSONSerialization.jsonObject(with: Data(detailText.utf8))).flatMap { output($0) }
        parsed.setObject(Box(value), forKey: detailText as NSString)
        return value
    }

    /// The `detail` the projection keeps: a path the item names beside its output is added to it, so the row can draw it.
    static func projectedDetail(item: [String: Any], detail: String?) -> String? {
        guard let path = viewedImagePath(item) else { return detail }
        let output = item["output"] ?? item["result"]
        if split(output) != nil { return detail }
        let content: [Any] = (output as? [Any]) ?? detail.map { [["type": "text", "text": $0]] } ?? []
        return LiveGoatCoreClientProjections.encodeJSON(["viewedImagePath": path, "content": content] as [String: Any])
    }

    // MARK: - A fetched turn item

    /// A `get_turn_item` answer as the row shows it: the images apart, and the rest read by `ThreadWorkItemDetailParser`.
    static func fetchedDetail(rawJSON: String, activity: ThreadFeedActivity) -> (detail: ThreadWorkItemFetchedDetail?, images: [ThreadToolImage]) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return (ThreadWorkItemDetailParser.parse(rawJSON: rawJSON, activity: activity), [])
        }
        let unwrapped = (root["value"] as? [String: Any]) ?? root
        var item = (unwrapped["turnItem"] as? [String: Any]) ?? (unwrapped["item"] as? [String: Any]) ?? unwrapped
        if let body = item["body"] as? [String: Any] {
            item.merge(body) { _, new in new }
            item["body"] = nil
        }
        let key = item["output"] != nil ? "output" : "result"
        guard let parts = split(item[key], itemViewedImagePath: viewedImagePath(item)) else {
            return (ThreadWorkItemDetailParser.parse(rawJSON: rawJSON, activity: activity), [])
        }
        item[key] = parts.remainder
        let parsed = ThreadWorkItemDetailParser.parse(
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["turnItem": item]), activity: activity
        )
        var images = parsed?.images ?? []
        for image in parts.images.compactMap(\.outputImage) where !images.contains(where: { $0.id == image.id }) {
            images.append(image)
        }
        let detail = ThreadWorkItemFetchedDetail(
            callText: parsed?.callText, outputText: parsed?.outputText, links: parsed?.links ?? [],
            images: images, screenCell: parsed?.screenCell, exitCode: parsed?.exitCode
        )
        return (detail, parts.images)
    }
}
