import Foundation

// MARK: - Rich Fenced Block Detection

/// Supported rich visual fence types matching shipping GOAT 2 Mobile RN renderers.
public enum RichBlockKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case chartJson = "chart-json"
    case liveHtml = "live-html"
    case html = "html"
    case mermaid = "mermaid"
    case svg = "svg"
}

/// Display layout mode parsed from fence info string metadata (`mode=wide` vs default `inline`).
public enum RichBlockDisplayMode: String, Sendable, Equatable, Hashable {
    case inline
    case wide
}

/// Optional metadata parsed from a rich block fence info line (e.g. `live-html mode=wide title="Build Matrix"`).
public struct RichFenceMetadata: Sendable, Equatable, Hashable {
    public let displayMode: RichBlockDisplayMode
    public let title: String?

    public init(displayMode: RichBlockDisplayMode = .inline, title: String? = nil) {
        self.displayMode = displayMode
        self.title = title
    }
}

/// A detected rich visual block extracted from assistant markdown.
public struct RichDetectedBlock: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: RichBlockKind
    public let languageTag: String
    public let meta: RichFenceMetadata
    public let rawContent: String
    public let isClosed: Bool
    public let lineRange: ClosedRange<Int>

    public init(
        id: String,
        kind: RichBlockKind,
        languageTag: String,
        meta: RichFenceMetadata,
        rawContent: String,
        isClosed: Bool,
        lineRange: ClosedRange<Int>
    ) {
        self.id = id
        self.kind = kind
        self.languageTag = languageTag
        self.meta = meta
        self.rawContent = rawContent
        self.isClosed = isClosed
        self.lineRange = lineRange
    }
}

/// Partitioned markdown document segment preserving prose/code order alongside rich visual blocks.
public enum RichDocumentSegment: Identifiable, Sendable, Equatable {
    case markdown(id: String, text: String)
    case richBlock(RichDetectedBlock)

    public var id: String {
        switch self {
        case .markdown(let id, _): return id
        case .richBlock(let block): return block.id
        }
    }
}

/// Parses fenced `chart-json`, `live-html`, `html`, `mermaid`, and `svg` blocks from markdown.
/// Routes live execution through Rust `wire_rich_ffi.rs` (`rich_extract_segments_json`, `rich_route_fence_json`).
public enum RichBlockDetector {
    /// Classifies a normalized fence language tag into a rich visual renderer kind.
    public static func classifyFenceLanguage(_ rawLanguage: String) -> RichBlockKind? {
        let trimmed = rawLanguage.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains(where: \.isWhitespace) else { return nil }
        #if canImport(GoatClientCore)
        if let routed = RustRichContentBridge.routeFence(info: trimmed, isClosed: true) {
            return RichBlockKind(rawValue: routed.kindRaw)
        }
        return nil
        #else
        let normalized = trimmed.lowercased().replacingOccurrences(of: "_", with: "-")
        switch normalized {
        case "chart-json", "chartjson", "chart": return .chartJson
        case "live-html", "livehtml": return .liveHtml
        case "html", "html-render": return .html
        case "mermaid": return .mermaid
        case "svg": return .svg
        default: return nil
        }
        #endif
    }

    #if !canImport(GoatClientCore)
    private static let wideModeRegex = try? NSRegularExpression(
        pattern: #"(?:^|\s)(?:mode=)?wide(?:\s|$)"#,
        options: [.caseInsensitive]
    )
    #endif

    /// Parses fence metadata matching `@goat2/client` `parseLiveHtmlFenceMeta`.
    public static func parseFenceMetadata(_ rawMeta: String) -> RichFenceMetadata {
        let trimmed = rawMeta.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return RichFenceMetadata() }
        #if canImport(GoatClientCore)
        return RustRichContentBridge.routeFence(info: "live-html \(trimmed)", isClosed: true)?.meta ?? RichFenceMetadata()
        #else
        let isWide = wideModeRegex?.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil
        var parsedTitle: String?
        var counter = MarkdownScanCounter()
        if let candidate = RichLineScanners.fenceTitle(in: trimmed, quotedMayBeEmpty: false, counter: &counter)?
            .trimmingCharacters(in: .whitespacesAndNewlines), !candidate.isEmpty {
            parsedTitle = String(candidate.prefix(200))
        }
        return RichFenceMetadata(displayMode: isWide ? .wide : .inline, title: parsedTitle)
        #endif
    }

    /// Returns all rich blocks detected in `markdown` in document order.
    public static func detectBlocks(in markdown: String) -> [RichDetectedBlock] {
        extractSegments(from: markdown).compactMap { segment in
            if case .richBlock(let block) = segment { return block }
            return nil
        }
    }

    /// Splits `markdown` into interleaved plain markdown segments and detected rich visual blocks.
    public static func extractSegments(from markdown: String) -> [RichDocumentSegment] {
        guard !markdown.isEmpty else { return [] }
        #if canImport(GoatClientCore)
        if let extracted = RustRichContentBridge.extractSegments(from: markdown) {
            return extracted.segments
        }
        return markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? []
            : [.markdown(id: "md-0", text: markdown)]
        #else
        let lines = markdown.replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var segments: [RichDocumentSegment] = []
        var markdownBuffer: [String] = []
        var segmentCounter = 0

        func flushMarkdown() {
            let text = markdownBuffer.joined(separator: "\n")
            markdownBuffer.removeAll(keepingCapacity: true)
            if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                segments.append(.markdown(id: "md-\(segmentCounter)", text: text))
                segmentCounter += 1
            }
        }

        var index = 0
        while index < lines.count {
            let line = lines[index]
            if let opener = FenceOpenerScan.parse(line, indent: .threeSpaces, forbidden: "\r\n"),
               !opener.hasInvalidBacktickInfo {
                let info = jsTrim(opener.info)
                let parts = info.split(maxSplits: 1, whereSeparator: { $0.isWhitespace })
                let language = parts.first.map(String.init) ?? ""
                let meta = parts.count > 1 ? String(parts[1]) : ""
                if let kind = classifyFenceLanguage(language) {
                    flushMarkdown()
                    let startLine = index
                    var contentLines: [String] = []
                    var isClosed = false
                    index += 1
                    while index < lines.count {
                        if MarkdownBlockParser.isClosingFence(lines[index], char: opener.marker, minLength: opener.length) {
                            isClosed = true
                            break
                        }
                        contentLines.append(lines[index])
                        index += 1
                    }
                    let endLine = isClosed ? index : max(startLine, lines.count - 1)
                    segments.append(.richBlock(RichDetectedBlock(
                        id: "rich-\(segmentCounter)-\(kind.rawValue)",
                        kind: kind,
                        languageTag: language,
                        meta: parseFenceMetadata(meta),
                        rawContent: contentLines.joined(separator: "\n"),
                        isClosed: isClosed,
                        lineRange: startLine...endLine
                    )))
                    segmentCounter += 1
                    if isClosed { index += 1 }
                    continue
                }
                markdownBuffer.append(line)
                index += 1
                while index < lines.count {
                    let innerLine = lines[index]
                    markdownBuffer.append(innerLine)
                    index += 1
                    if MarkdownBlockParser.isClosingFence(innerLine, char: opener.marker, minLength: opener.length) { break }
                }
                continue
            }
            markdownBuffer.append(line)
            index += 1
        }
        flushMarkdown()
        return segments
        #endif
    }
}
