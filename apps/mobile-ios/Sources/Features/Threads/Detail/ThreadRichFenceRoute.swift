import SwiftUI

/// Where a fenced block renders (RN `AssistantMarkdownBlocks.tsx:189-241`, `native/EnrichedMarkdownText.tsx:62-80`):
/// `chart-json` draws the chart card, `live-html` the live visual, a closed `mermaid` fence the diagram. `html`,
/// `svg` and everything else stay code blocks, and an open mermaid fence stays code until it closes.
public enum ThreadRichFenceRoute: Equatable, Sendable {
    case chart
    case liveHtml
    case mermaid
    case code

    public static func route(language: String?, isClosed: Bool) -> ThreadRichFenceRoute {
        guard let language = fenceLanguage(language), let kind = RichBlockDetector.classifyFenceLanguage(language) else { return .code }
        switch kind {
        case .chartJson: return .chart
        case .liveHtml: return .liveHtml
        case .mermaid: return isClosed ? .mermaid : .code
        case .html, .svg: return .code
        }
    }

    /// The fence's language: the first word of its info string (`live-html title="Plan"` is `live-html`).
    public static func fenceLanguage(_ info: String?) -> String? {
        info?.split(whereSeparator: { $0.isWhitespace }).first.map(String.init)
    }

    /// The `title=` a `live-html` fence names after its language, quoted or bare, trimmed; blank is none
    /// (RN `parseLiveVisualFenceMeta`, `packages/goat2-client/src/liveVisualFence.ts:15-30`). A scan: the regex ran out
    /// of ICU's backtracking stack on a long info string and lost the title.
    public static func fenceTitle(_ info: String?) -> String? {
        guard let info else { return nil }
        var counter = MarkdownScanCounter()
        let title = RichLineScanners.fenceTitle(in: info, quotedMayBeEmpty: true, counter: &counter)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return title?.isEmpty == false ? title : nil
    }

    // RN codeBlockMarkdown.ts accepts backticks in info but excludes all JS dot line terminators.
    static func streamingFence(_ line: String) -> FenceOpenerScan.Opener? {
        FenceOpenerScan.parse(line, indent: .threeSpaces, forbidden: "\n\r\u{2028}\u{2029}")
    }

    /// True when the markdown ends inside a fence that has not closed yet.
    public static func endsInsideOpenFence(_ markdown: String) -> Bool {
        var open: (char: Character, length: Int)?
        for rawLine in markdown.components(separatedBy: "\n") {
            guard let fence = streamingFence(rawLine) else { continue }
            if let current = open {
                if fence.marker == current.char, fence.length >= current.length,
                   fence.info.unicodeScalars.allSatisfy(isJSWhitespace) {
                    open = nil
                }
            } else {
                open = (fence.marker, fence.length)
            }
        }
        return open != nil
    }
}

/// A fenced block drawn by its route.
struct ThreadFencedBlockView: View {
    let language: String?
    let code: String
    let isClosed: Bool
    let insideBorderedSurface: Bool

    var body: some View {
        switch ThreadRichFenceRoute.route(language: language, isClosed: isClosed) {
        case .chart:
            NativeChartCardView(rawJSON: code, isFinal: isClosed)
        case .liveHtml:
            LiveHtmlWebView(fragment: code, isFinal: isClosed, title: ThreadRichFenceRoute.fenceTitle(language))
        case .mermaid:
            MermaidDiagramView(source: code)
        case .code:
            ThreadCodeBlockView(
                language: ThreadRichFenceRoute.fenceLanguage(language),
                code: code,
                insideBorderedSurface: insideBorderedSurface,
                isFinal: isClosed
            )
        }
    }
}

