import SwiftUI

/// Where a fenced block renders (RN `AssistantMarkdownBlocks.tsx:189-241`, `native/EnrichedMarkdownText.tsx:62-80`):
/// `chart-json` draws the chart card, `live-html` the live visual, a closed `mermaid` fence the diagram and, with Render
/// math on, a closed `math` fence the formula. `html`, `svg` and everything else stay code blocks, and an open mermaid or
/// math fence stays code until it closes.
public enum ThreadRichFenceRoute: Equatable, Sendable {
    case chart
    case liveHtml
    case mermaid
    case math
    case code

    public static func route(
        language: String?, isClosed: Bool, rendersMath: Bool = GoatReadingPreferences.shared.rendersMath
    ) -> ThreadRichFenceRoute {
        guard let language = fenceLanguage(language) else { return .code }
        if language.lowercased() == "math" { return isClosed && rendersMath ? .math : .code }
        guard let kind = RichBlockDetector.classifyFenceLanguage(language) else { return .code }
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

/// Sends a live visual's `goat.sendPrompt` text to the conversation that shows it. Equal while the conversation is the
/// same, so a re-render of the chat does not redraw every fenced block.
struct LiveHtmlSendPromptAction: Equatable {
    let scope: String
    let send: @MainActor @Sendable (String) -> Void

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.scope == rhs.scope }

    /// A thread's feed: the prompt is queued on the thread like a message sent while it works, and the composer's draft
    /// stays. A refusal shows where a failed send does.
    @MainActor
    static func thread(_ viewModel: ThreadDetailViewModel) -> Self {
        Self(scope: "thread:\(viewModel.threadID)") { [weak viewModel] prompt in
            Task { @MainActor in
                do { try await viewModel?.queueMcpAppMessage(prompt) }
                catch { viewModel?.sendErrorMessage = GoatCoreError.userFacingMessage(for: error) }
            }
        }
    }
}

private struct LiveHtmlSendPromptKey: EnvironmentKey {
    static let defaultValue: LiveHtmlSendPromptAction? = nil
}

extension EnvironmentValues {
    /// Set by a chat that is not a thread feed (the bot chat); a thread feed's own model serves the rest.
    var liveHtmlSendPrompt: LiveHtmlSendPromptAction? {
        get { self[LiveHtmlSendPromptKey.self] }
        set { self[LiveHtmlSendPromptKey.self] = newValue }
    }
}

/// A fenced block drawn by its route.
struct ThreadFencedBlockView: View {
    @Environment(\.liveHtmlSendPrompt) private var sendPrompt
    @Environment(\.threadMcpAppContext) private var threadContext
    @Environment(\.openURL) private var openURL
    let language: String?
    let code: String
    let isClosed: Bool
    let insideBorderedSurface: Bool
    var isMuted = false

    var body: some View {
        switch ThreadRichFenceRoute.route(language: language, isClosed: isClosed) {
        case .chart:
            Self.chartCard(info: language, code: code, isClosed: isClosed)
                .artifactSaveable(.chart, source: code, title: ThreadRichFenceRoute.fenceTitle(language), isFinal: isClosed)
        case .liveHtml:
            LiveHtmlWebView(
                fragment: code,
                isFinal: isClosed,
                title: ThreadRichFenceRoute.fenceTitle(language),
                onOpenExternalURL: { openURL($0) },
                onSendPrompt: Self.promptHandler(sendPrompt ?? threadContext.map { .thread($0.viewModel) })
            )
            .artifactSaveable(.liveHtml, source: code, title: ThreadRichFenceRoute.fenceTitle(language), isFinal: isClosed)
        case .mermaid:
            MermaidDiagramView(source: code)
                .artifactSaveable(.mermaid, source: code)
        case .math:
            NativeMathBlockView(
                latex: code.trimmingCharacters(in: .whitespacesAndNewlines),
                isMuted: isMuted,
                insideBorderedSurface: insideBorderedSurface
            )
        case .code:
            ThreadCodeBlockView(
                language: ThreadRichFenceRoute.fenceLanguage(language),
                code: code,
                insideBorderedSurface: insideBorderedSurface,
                isFinal: isClosed
            )
        }
    }

    static func chartCard(info: String?, code: String, isClosed: Bool) -> NativeChartCardView {
        NativeChartCardView(rawJSON: code, title: ThreadRichFenceRoute.fenceTitle(info), isFinal: isClosed)
    }

    /// Nil outside a conversation that takes messages, so the visual's prompt goes nowhere.
    static func promptHandler(_ action: LiveHtmlSendPromptAction?) -> ((String) -> Void)? {
        guard let action else { return nil }
        return { prompt in
            let text = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { action.send(text) }
        }
    }
}

