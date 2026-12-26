import Foundation

/// A tool screenshot that lives in the workspace. When a tool opened an image file the host can serve, it sends the
/// file's path in place of the bytes. The feed draws images by attachment ID, so the path travels in one, and
/// `LiveGoatCoreClient.loadSentAttachment` loads it from the workspace. The tool call is part of the ID because a later
/// call may write a new picture to the same path.
enum ThreadViewedImageReference {
    private static let prefix = "goat-viewed-image:"

    static func attachmentID(itemID: String, path: String) -> String {
        let item = itemID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
        return "\(prefix)\(item):\(path)"
    }

    static func path(fromAttachmentID id: String) -> String? {
        guard id.hasPrefix(prefix), let separator = id.dropFirst(prefix.count).firstIndex(of: ":") else { return nil }
        let path = String(id[id.index(after: separator)...])
        return path.isEmpty ? nil : path
    }
}

// MARK: - Build 19 Turn Item Detail & Search Result Parser

/// Parses `get_turn_item` payloads matching RN `itemDetail.ts` (full input, output text, links, images, ScreenCell merge).
public enum ThreadWorkItemDetailParser {
    private static let maxBlockDepth = 4
    private static let maxImages = 8
    private static let supportedImageMimes: Set<String> = ["image/png", "image/jpeg", "image/jpg", "image/webp", "image/gif"]
    private static let viewedImageExtensions: Set<String> = [
        "avif", "bmp", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "tif", "tiff", "webp",
    ]
    private static let viewedImageKeys = ["viewedImagePath", "viewed_image_path"]

    /// True when output the feed received inline (as JSON text) holds an image block. Only the full item can draw it.
    static func outputNamesImages(_ outputText: String?) -> Bool {
        guard let outputText, let first = outputText.first, first == "{" || first == "[" else { return false }
        return outputText.contains(#""type":"image"#) || outputText.contains(#""type": "image"#)
    }

    /// Parses raw `get_turn_item` JSON (or plain text fallback from mock `loadKeptItemOutput`) into a full detail record.
    public static func parse(rawJSON: String, activity: ThreadFeedActivity) -> ThreadWorkItemFetchedDetail? {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(trimmed) else {
            if isNonObjectJSONLiteral(trimmed) { return nil }
            return ThreadWorkItemFetchedDetail(outputText: rawJSON)
        }
        let unwrapped = (root["value"] as? [String: Any]) ?? root
        let itemObj = (unwrapped["turnItem"] as? [String: Any])
            ?? (unwrapped["item"] as? [String: Any])
            ?? unwrapped
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        let rawType = ((bodyObj["type"] as? String) ?? (itemObj["type"] as? String) ?? "").lowercased()

        let rawInput = bodyObj["input"] ?? itemObj["input"] ?? bodyObj["arguments"] ?? itemObj["arguments"] ?? bodyObj["command"]
        let callText = formatInputValue(rawInput, isCommand: activity.kind == .commandExecution || rawType == "command_execution")
        let rawOutput = bodyObj["output"] ?? itemObj["output"] ?? bodyObj["result"] ?? itemObj["result"] ?? bodyObj["text"]

        let links = collectOutputLinks(rawOutput, depth: 0)
        var images = collectImages(rawOutput, itemID: activity.id)
        if images.isEmpty, let path = viewedImagePath(in: bodyObj) ?? viewedImagePath(in: itemObj) ?? viewedImagePath(in: rawOutput) {
            images = [viewedImage(path: path, mimeType: nil, itemID: activity.id)]
        }
        let outputText = formatOutputValue(rawOutput, hasImageBlocks: !images.isEmpty, omitLinks: !links.isEmpty)
            // Without a text the row shows the JSON the feed received inline, under the picture it describes.
            ?? (activity.outputNamesImages && !images.isEmpty ? "" : nil)
        let exitCode = (bodyObj["exitCode"] as? NSNumber)?.intValue ?? (itemObj["exitCode"] as? NSNumber)?.intValue

        var parsedScreenCell: ThreadScreenCellData?
        if activity.screenCell != nil || rawType == "screen_cell" {
            let toolName = (bodyObj["toolName"] as? String) ?? (itemObj["toolName"] as? String) ?? ""
            let fresh = rawType == "screen_cell"
                ? ThreadScreenCellParser.parseScreenCellItem(bodyObj, hostTitle: activity.label)
                : (ThreadScreenCellParser.parseDynamicToolScreenCell(
                    bodyObj, toolName: toolName.isEmpty ? "screen_run" : toolName,
                    hostTitle: activity.label, lifecycle: activity.lifecycle
                ) ?? ThreadScreenCellParser.parseScreenCellItem(bodyObj, hostTitle: activity.label))
            parsedScreenCell = mergeScreenCell(existing: activity.screenCell, fetched: fresh)
            if let sc = parsedScreenCell {
                for img in sc.images where !images.contains(where: { $0.id == img.attachmentID }) {
                    images.append(.attachment(img))
                }
            }
        }

        let detail = ThreadWorkItemFetchedDetail(
            callText: callText, outputText: outputText, links: links,
            images: images, screenCell: parsedScreenCell, exitCode: exitCode
        )
        return detail.hasRenderableContent ? detail : nil
    }

    private static func mergeScreenCell(existing: ThreadScreenCellData?, fetched: ThreadScreenCellData) -> ThreadScreenCellData {
        guard let existing else { return fetched }
        return ThreadScreenCellData(
            title: fetched.usesActionFallbackTitle ? existing.title : fetched.title,
            usesActionFallbackTitle: fetched.usesActionFallbackTitle && existing.usesActionFallbackTitle,
            targetLabel: fetched.targetLabel ?? existing.targetLabel, targetKind: fetched.targetKind ?? existing.targetKind,
            activityLabel: fetched.activityLabel ?? existing.activityLabel, actionCount: fetched.actionCount ?? existing.actionCount,
            action: fetched.action == "run" ? existing.action : fetched.action, status: fetched.status,
            durationMs: fetched.durationMs ?? existing.durationMs, durationLabel: fetched.durationLabel ?? existing.durationLabel,
            images: fetched.images.isEmpty ? existing.images : fetched.images,
            receipts: fetched.receipts.isEmpty ? existing.receipts : fetched.receipts,
            diagnosticNote: fetched.diagnosticNote ?? existing.diagnosticNote,
            engineLabel: fetched.engineLabel ?? existing.engineLabel, engineReason: fetched.engineReason ?? existing.engineReason
        )
    }

    private static func formatInputValue(_ raw: Any?, isCommand: Bool) -> String? {
        guard let raw else { return nil }
        if isCommand, let str = raw as? String { return str.feedTrimmedNonEmpty }
        if LiveGoatCoreClientFeedProjection.isSummarizedValue(raw) {
            return LiveGoatCoreClientFeedProjection.summarizedSummaryText(raw)
        }
        if let dict = raw as? [String: Any], !dict.isEmpty {
            let lines = dict.keys.sorted().compactMap { key -> String? in
                guard let val = dict[key], !(val is NSNull) else { return "\(key) null" }
                if let s = val as? String { return s.isEmpty ? "\(key) \"\"" : "\(key) \(s)" }
                if let encoded = prettyJSONString(val, pretty: false) { return "\(key) \(encoded)" }
                return "\(key) \(val)"
            }
            return lines.isEmpty ? nil : lines.joined(separator: "\n")
        }
        return formatOutputValue(raw, hasImageBlocks: false, omitLinks: false)
    }

    private static func formatOutputValue(_ raw: Any?, hasImageBlocks: Bool, omitLinks: Bool) -> String? {
        guard let raw, !(raw is NSNull) else { return nil }
        if let text = textFromBlocks(raw, depth: 0, omitImages: hasImageBlocks, omitLinks: omitLinks) {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : prettyJSONIfObject(trimmed)
        }
        return prettyJSONString(raw, pretty: true)
    }

    private static func textFromBlocks(_ value: Any, depth: Int, omitImages: Bool, omitLinks: Bool) -> String? {
        guard depth <= maxBlockDepth else { return nil }
        if let str = value as? String { return str }
        if let arr = value as? [Any] {
            let parts = arr.map { textFromBlocks($0, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks) }
            guard parts.allSatisfy({ $0 != nil }) else { return nil }
            return parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n")
        }
        guard let dict = value as? [String: Any] else { return nil }
        let blockType = (dict["type"] as? String)?.lowercased()
        if blockType == "text", let text = dict["text"] as? String { return text }
        if blockType == "image" { return omitImages ? "" : GoatL10n.sourceText("[image]") }
        if blockType == "image_omitted" {
            return omitImages && viewedImagePath(in: dict) != nil ? "" : GoatL10n.sourceText("[image not available]")
        }
        if omitLinks, parseOutputLink(dict) != nil { return "" }
        if blockType == "resource_link", let uri = dict["uri"] as? String { return uri }
        if blockType == "resource", let res = dict["resource"] as? [String: Any] {
            if let text = res["text"] as? String { return text }
            if let uri = res["uri"] as? String { return uri }
        }
        let nonErrKeys = contentKeys(of: dict)
        if nonErrKeys == ["content"], let content = dict["content"] {
            return textFromBlocks(content, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks)
        }
        if nonErrKeys == ["content", "structuredContent"], let content = dict["content"] {
            if let text = textFromBlocks(content, depth: depth + 1, omitImages: omitImages, omitLinks: omitLinks),
               !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return text
            }
            if omitLinks, !collectOutputLinks(content, depth: depth + 1).isEmpty { return "" }
            return dict["structuredContent"].flatMap { prettyJSONString($0, pretty: true) }
        }
        return nil
    }

    private static func collectOutputLinks(_ raw: Any?, depth: Int) -> [ThreadWorkItemOutputLink] {
        guard depth <= maxBlockDepth, let raw else { return [] }
        if let arr = raw as? [Any] {
            return arr.flatMap { collectOutputLinks($0, depth: depth + 1) }
        }
        guard let dict = raw as? [String: Any] else { return [] }
        if let link = parseOutputLink(dict) { return [link] }
        let nonErrKeys = contentKeys(of: dict)
        if nonErrKeys.contains("content"), nonErrKeys.isSubset(of: ["content", "structuredContent"]) {
            return collectOutputLinks(dict["content"], depth: depth + 1)
        }
        return []
    }

    /// The keys that carry output; error flags and the viewed path are metadata.
    private static func contentKeys(of dict: [String: Any]) -> Set<String> {
        Set(dict.keys).subtracting(["isError", "is_error"] + viewedImageKeys)
    }

    private static func parseOutputLink(_ dict: [String: Any]) -> ThreadWorkItemOutputLink? {
        let blockType = (dict["type"] as? String)?.lowercased()
        if blockType == "resource_link", let uri = (dict["uri"] as? String)?.feedTrimmedNonEmpty {
            let name = (dict["title"] as? String)?.feedTrimmedNonEmpty
                ?? (dict["name"] as? String)?.feedTrimmedNonEmpty
                ?? uri
            return ThreadWorkItemOutputLink(uri: uri, name: name)
        }
        if blockType == "resource", let res = dict["resource"] as? [String: Any],
           res["text"] as? String == nil,
           let uri = (res["uri"] as? String)?.feedTrimmedNonEmpty {
            let name = (res["title"] as? String)?.feedTrimmedNonEmpty
                ?? (res["name"] as? String)?.feedTrimmedNonEmpty
                ?? uri
            return ThreadWorkItemOutputLink(uri: uri, name: name)
        }
        return nil
    }

    /// The images of a tool result, in block order: inline base64, images the host stored as attachments
    /// (`tool_images.rs`), and images it left in the workspace (`image_omitted` with a `viewedImagePath`).
    private static func collectImages(_ raw: Any?, itemID: String) -> [ThreadWorkItemOutputImage] {
        guard let raw else { return [] }
        let blocks: [Any]
        if let arr = raw as? [Any] { blocks = arr }
        else if let dict = raw as? [String: Any], let arr = dict["content"] as? [Any] { blocks = arr }
        else { blocks = [raw] }
        var images: [ThreadWorkItemOutputImage] = []
        for (idx, block) in blocks.enumerated() {
            guard images.count < maxImages, let dict = block as? [String: Any],
                  let image = outputImage(dict, index: idx, itemID: itemID),
                  !images.contains(where: { $0.id == image.id }) else { continue }
            images.append(image)
        }
        return images
    }

    private static func outputImage(_ dict: [String: Any], index: Int, itemID: String) -> ThreadWorkItemOutputImage? {
        let blockType = (dict["type"] as? String)?.lowercased()
        if blockType == "image_omitted" {
            return viewedImagePath(in: dict).map { viewedImage(path: $0, mimeType: dict["mimeType"] as? String, itemID: itemID) }
        }
        guard blockType == "image" else { return nil }
        let source = dict["source"] as? [String: Any]
        let mime = ((source?["media_type"] as? String) ?? (dict["mimeType"] as? String) ?? "").lowercased()
        guard supportedImageMimes.contains(mime) else { return nil }
        if let id = (dict["attachmentId"] as? String)?.feedTrimmedNonEmpty {
            guard isAttachmentID(id) else { return nil }
            return .attachment(ThreadScreenCellImage(
                attachmentID: id, mimeType: mime, byteLen: (dict["sizeBytes"] as? NSNumber)?.intValue
            ))
        }
        if let source, (source["type"] as? String)?.lowercased() != "base64" { return nil }
        let b64 = (source?["data"] as? String) ?? (dict["data"] as? String) ?? ""
        guard !b64.isEmpty, let data = Data(base64Encoded: b64, options: .ignoreUnknownCharacters), !data.isEmpty else { return nil }
        return .base64(id: "b64-\(index)-\(data.count)", mimeType: mime, data: data)
    }

    private static func viewedImage(path: String, mimeType: String?, itemID: String) -> ThreadWorkItemOutputImage {
        .attachment(ThreadScreenCellImage(
            attachmentID: ThreadViewedImageReference.attachmentID(itemID: itemID, path: path),
            mimeType: mimeType?.lowercased() ?? "image/png"
        ))
    }

    /// The image file a tool viewed. Other file types are refused, as in RN (`isWorkspaceImagePreviewPath`).
    private static func viewedImagePath(in raw: Any?) -> String? {
        guard let dict = raw as? [String: Any] else { return nil }
        guard let path = viewedImageKeys.lazy.compactMap({ (dict[$0] as? String)?.feedTrimmedNonEmpty }).first,
              viewedImageExtensions.contains((path as NSString).pathExtension.lowercased()),
              path.count <= 4096, path.rangeOfCharacter(from: .controlCharacters) == nil else { return nil }
        return path
    }

    /// Tool output is written by the tool, so an ID must look like one the host makes, never like a path or URL.
    private static func isAttachmentID(_ id: String) -> Bool {
        id.count <= 128 && id.utf8.allSatisfy { byte in
            switch byte {
            case UInt8(ascii: "a")...UInt8(ascii: "z"), UInt8(ascii: "A")...UInt8(ascii: "Z"),
                 UInt8(ascii: "0")...UInt8(ascii: "9"), UInt8(ascii: "_"), UInt8(ascii: "-"): true
            default: false
            }
        }
    }

    private static func prettyJSONString(_ raw: Any, pretty: Bool) -> String? {
        guard JSONSerialization.isValidJSONObject(raw) else {
            if let s = raw as? String { return s }
            // Distinguish CFBoolean from integer 0/1 (`NSNumber(0) as? Bool` bridges to `false` on Darwin).
            if let n = raw as? NSNumber {
                return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue
            }
            if let b = raw as? Bool { return b ? "true" : "false" }
            return nil
        }
        let opts: JSONSerialization.WritingOptions = pretty ? [.prettyPrinted, .sortedKeys] : [.sortedKeys]
        guard let data = try? JSONSerialization.data(withJSONObject: raw, options: opts),
              let str = String(data: data, encoding: .utf8),
              str != "{}", str != "[]" else { return nil }
        return str
    }

    private static func prettyJSONIfObject(_ text: String) -> String {
        guard text.hasPrefix("{") || text.hasPrefix("["),
              let data = text.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data),
              let pretty = prettyJSONString(obj, pretty: true) else { return text }
        return pretty
    }

    private static func isNonObjectJSONLiteral(_ trimmed: String) -> Bool {
        guard let data = trimmed.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return false
        }
        return !(parsed is String)
    }
}
