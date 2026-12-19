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
    /// (RN `parseLiveVisualFenceMeta`, `packages/goat2-client/src/liveVisualFence.ts:15-30`).
    public static func fenceTitle(_ info: String?) -> String? {
        guard let info,
              let regex = try? NSRegularExpression(pattern: #"(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+))"#, options: [.caseInsensitive]),
              let match = regex.firstMatch(in: info, range: NSRange(info.startIndex..., in: info)) else { return nil }
        let title = (1...3).lazy.compactMap { Range(match.range(at: $0), in: info).map { String(info[$0]) } }.first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return title?.isEmpty == false ? title : nil
    }

    /// True when the markdown ends inside a fence that has not closed yet.
    public static func endsInsideOpenFence(_ markdown: String) -> Bool {
        var open: (char: Character, length: Int)?
        for rawLine in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            guard let first = line.first, first == "\u{60}" || first == "~" else { continue }
            let run = line.prefix { $0 == first }.count
            guard run >= 3 else { continue }
            if let current = open {
                if first == current.char, run >= current.length, line.dropFirst(run).trimmingCharacters(in: .whitespaces).isEmpty {
                    open = nil
                }
            } else {
                open = (first, run)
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
            ThreadCodeBlockView(language: ThreadRichFenceRoute.fenceLanguage(language), code: code, insideBorderedSurface: insideBorderedSurface)
        }
    }
}

