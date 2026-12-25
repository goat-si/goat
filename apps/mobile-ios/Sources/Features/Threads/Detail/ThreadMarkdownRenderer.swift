import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private struct GoatOpenThreadReferenceKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> Void)? = nil
}

private struct GoatOpenFeedFileKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable (String, Int?) -> Void)? = nil
}

public extension EnvironmentValues {
    var goatOpenFeedFile: (@MainActor @Sendable (String, Int?) -> Void)? {
        get { self[GoatOpenFeedFileKey.self] }
        set { self[GoatOpenFeedFileKey.self] = newValue }
    }
    /// Internal router hook for `goat-thread://` inline thread reference chips (`INLINE-THREAD-REF-01`).
    var goatOpenThreadReference: (@Sendable (String) -> Void)? {
        get { self[GoatOpenThreadReferenceKey.self] }
        set { self[GoatOpenThreadReferenceKey.self] = newValue }
    }
}

/// Deterministic link dispatch classification for markdown URLs (`goat-thread://` vs web vs unsafe).
public enum ThreadOpenURLResolution: Sendable, Equatable {
    case handledInternally(threadID: String)
    case fallbackToSystemURL(URL)
    case discarded
}


/// Renders parsed markdown blocks (headings H1–H6, paragraphs, bullet/nested/ordered lists,
/// blockquotes, bounded pipe tables, horizontal rules, and fenced code blocks) on flat neutral surfaces.
public struct ThreadMarkdownRendererView: View {
    @Environment(\.goatPalette) private var palette
    /// Set on assistant replies, sent messages and markdown artifacts: their GenUI fences render as cards.
    @Environment(\.genUiHost) private var genUiHost
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    /// Lays the reply out in steps while it is out of sight.
    @Environment(\.threadFeedRowBuild) private var rowBuild
    public let markdown: String
    private let precomputedBlocks: [MarkdownBlock]?
    private let precomputedDocument: RustRichMarkdownParsedDocument?
    private let isMutedProse: Bool
    private let insideBorderedSurface: Bool
    private let onOpenThreadReference: ((String) -> Void)?
    /// The streaming tail ends inside an open fence; its last code block has not closed yet.
    private let trailingFenceOpen: Bool
    /// False joins a paragraph's single line breaks with a space (RN FileMarkdownPreview); the feed keeps them.
    private var preserveSoftBreaks = true
    /// What the message has left for GenUI cards here: all of it, or for the body of a fold what came before it left.
    private var genUiBudget = GenUiBudget.message
    /// The body of a fold whose reply is still streaming into it.
    private var isStreamingFold = false

    public init(markdown: String) {
        self.markdown = markdown
        self.precomputedBlocks = nil
        self.precomputedDocument = nil
        self.isMutedProse = false
        self.insideBorderedSurface = false
        self.onOpenThreadReference = nil
        self.trailingFenceOpen = false
    }

    /// Markdown outside the feed, e.g. the Files preview, which joins soft breaks as RN's FileMarkdownPreview does.
    public init(markdown: String, preserveSoftBreaks: Bool) {
        self.init(markdown: markdown)
        self.preserveSoftBreaks = preserveSoftBreaks
    }

    public init(
        markdown: String,
        isMutedProse: Bool,
        insideBorderedSurface: Bool = false,
        onOpenThreadReference: ((String) -> Void)? = nil
    ) {
        self.markdown = markdown
        self.precomputedBlocks = nil
        self.precomputedDocument = nil
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        self.trailingFenceOpen = false
    }

    /// Accepts pre-computed blocks (e.g. from incremental streaming tail) to avoid reparsing on `@MainActor`.
    public init(
        blocks: [MarkdownBlock],
        isMutedProse: Bool = false,
        insideBorderedSurface: Bool = false,
        onOpenThreadReference: ((String) -> Void)? = nil,
        trailingFenceOpen: Bool = false
    ) {
        self.markdown = ""
        self.precomputedBlocks = blocks
        self.precomputedDocument = nil
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        self.trailingFenceOpen = trailingFenceOpen
    }

    internal init(
        parsedDocument: RustRichMarkdownParsedDocument,
        isMutedProse: Bool = false,
        insideBorderedSurface: Bool = false,
        onOpenThreadReference: ((String) -> Void)? = nil
    ) {
        self.markdown = ""
        self.precomputedBlocks = parsedDocument.blocks
        self.precomputedDocument = parsedDocument
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        self.trailingFenceOpen = parsedDocument.trailingFenceOpen
    }

    /// The body of a fold, which shares its message's GenUI budget.
    fileprivate func insideFold(budget: GenUiBudget, isStreaming: Bool) -> Self {
        var view = self
        view.genUiBudget = budget
        view.isStreamingFold = isStreaming
        return view
    }

    public var body: some View {
        let rustDoc: RustRichMarkdownParsedDocument? = precomputedDocument
            ?? (precomputedBlocks == nil
                ? RustRichMarkdownBridge.parseDocumentCached(markdown, preserveSoftBreaks: preserveSoftBreaks)
                : nil)
        let blocks = rustDoc?.renderBlocks ?? precomputedBlocks ?? []
        let lastFenceOpen = precomputedBlocks == nil ? (rustDoc?.trailingFenceOpen ?? false) : trailingFenceOpen
        let lastBlockID = blocks.last?.id
        // One GenUI budget for the message, in document order (RN assistantMarkdownGenUi.ts). A settled message is final
        // even when its last fence never closed (RN isFinal = closed || !streaming).
        let foldBlocks = rustDoc.map { doc in doc.detailsChildBlocksByBlockID.mapValues(doc.expandingLists(in:)) } ?? [:]
        let isStreamingFence = (isStreamingFold || precomputedBlocks != nil) && lastFenceOpen
        let genUiPlan = genUiHost == nil || !GenUiBlockPlan.mayHoldCards(blocks, foldBlocks: foldBlocks) ? nil
            : GenUiBlockPlan(blocks: blocks, lastBlockOpen: isStreamingFence, budget: genUiBudget, foldBlocks: foldBlocks)
        let tableAlignmentsByBlockID: [Int: [MarkdownTableAlignment]] = rustDoc?.tableAlignmentsByBlockID ?? [:]
        let segments = (precomputedBlocks == nil ? rowBuild : nil)?.shown(of: markdown) { ThreadMarkdownRendererSegments.segments(of: blocks, in: rustDoc) }
            ?? ThreadMarkdownRendererSegments.segments(of: blocks, in: rustDoc)[...]

        VStack(alignment: .leading, spacing: 8) {
            ForEach(segments) { segment in
                switch segment {
                case .proseGroup(_, let entries):
                    ThreadMarkdownProseSegmentView(
                        entries: entries,
                        rustDoc: rustDoc,
                        isMutedProse: isMutedProse,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )

                case .images(_, let images):
                    ThreadMarkdownImageGallery(images: images)

                case .artifactTemplate(_, let template):
                    ThreadArtifactTemplateCard(template: template)

                case .block(let block):
                    Group {
                        switch block {
                        case .codeBlock(let id, let language, let code):
                            if let card = genUiPlan?.cards[id] {
                                // A settled card that does not validate shows its fence as a code block (RN fencedCodeBlock).
                                GenUiCardView(code: code, isFinal: card.isFinal, title: card.title) {
                                    ThreadFencedBlockView(language: card.language, code: code, isClosed: true,
                                                          insideBorderedSurface: insideBorderedSurface)
                                }
                            } else {
                                ThreadFencedBlockView(
                                    language: language,
                                    code: code,
                                    isClosed: !(lastFenceOpen && id == lastBlockID),
                                    insideBorderedSurface: insideBorderedSurface,
                                    isMuted: isMutedProse
                                )
                            }

                        case .table(let id, let headers, let rows):
                            let resolvedAlignments = tableAlignmentsByBlockID[id]
                                ?? MarkdownBlockParser.cachedTableAlignments(headers: headers, rows: rows)
                                ?? Array(repeating: .leading, count: headers.count)
                            ThreadMarkdownTableView(
                                headers: headers,
                                alignments: resolvedAlignments,
                                rows: rows,
                                precomputedCellSpans: rustDoc?.tableCellSpansByBlockID[id],
                                insideBorderedSurface: insideBorderedSurface,
                                onOpenThreadReference: onOpenThreadReference
                            )

                        case .details(let id, let summary, let body, let initiallyOpen):
                            let childDocument: RustRichMarkdownParsedDocument? = rustDoc.flatMap { doc in
                                guard let childBlocks = doc.detailsChildBlocksByBlockID[id], !childBlocks.isEmpty else {
                                    return nil
                                }
                                return doc.child(blocks: childBlocks, trailingFenceOpen: isStreamingFence && id == lastBlockID)
                            }
                            MarkdownDetailsFoldView(
                                summary: summary,
                                summarySpans: rustDoc?.inlineSpansByBlockID[id],
                                bodyMarkdown: body,
                                childDocument: childDocument,
                                genUiBudget: genUiPlan?.foldBudgets[id] ?? genUiBudget,
                                isStreaming: isStreamingFence && id == lastBlockID,
                                initiallyOpen: initiallyOpen,
                                insideBorderedSurface: insideBorderedSurface,
                                onOpenThreadReference: onOpenThreadReference
                            )

                        case .mathBlock(_, let latex):
                            if GoatReadingPreferences.shared.rendersMath {
                                NativeMathBlockView(
                                    latex: latex,
                                    isMuted: isMutedProse,
                                    insideBorderedSurface: insideBorderedSurface
                                )
                            } else {
                                Text(verbatim: "$$\n\(latex)\n$$")
                                    .goatScaledFont(size: ThreadRNFeedStyle.bodyDesignSize)
                                    .lineSpacing(ThreadRNFeedStyle.bodyLineSpacing)
                                    .foregroundStyle(isMutedProse ? palette.foregroundMuted.color : palette.foreground.color)
                                    .textSelection(.enabled)
                            }

                        case .horizontalRule(_):
                            Divider()
                                .overlay(palette.border.color)
                                .padding(.vertical, 4)

                        case .blockquote(let id, _):
                            if let rustDoc, let held = rustDoc.containerChildBlocksByBlockID[id] {
                                MarkdownQuoteContainerView(
                                    document: rustDoc.child(blocks: held, trailingFenceOpen: lastFenceOpen && id == lastBlockID),
                                    alert: rustDoc.blockquoteAlertByBlockID[id],
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }

                        case .heading, .paragraph, .bulletList, .nestedBulletList, .orderedList, .nestedOrderedList:
                            EmptyView()
                        }
                    }
                    .padding(.leading, contentIndent(of: block, in: rustDoc))
                }
            }
        }
        // The body of a fold belongs to one part.
        .environment(\.threadFeedRowBuild, nil)
    }

    /// A block that belongs to a list item starts under the item's text.
    private func contentIndent(of block: MarkdownBlock, in document: RustRichMarkdownParsedDocument?) -> CGFloat {
        guard let indent = document?.contentIndentByBlockID[block.id] else { return 0 }
        let fontSize = GoatReadingPreferences.shared.metrics(for: dynamicTypeSize).pointSize(ThreadRNFeedStyle.bodyDesignSize)
        return ThreadMarkdownProseGroupBuilder.contentIndent(indent, fontSize: fontSize)
    }
}

/// Splits standalone video-link paragraphs (`[label](clip.mp4)`, bare `https://.../clip.mp4`) out of
/// contiguous prose groups so `ThreadMarkdownRendererView` renders them inline with `ThreadMarkdownVideoView`.
enum ThreadMarkdownRendererSegments {
    static func segments(of blocks: [MarkdownBlock], in document: RustRichMarkdownParsedDocument?) -> [ThreadMarkdownRenderSegment] {
        splittingStandaloneVideos(ThreadMarkdownProseGroupBuilder.group(
            blocks: blocks, inlineSpansByBlockID: document?.inlineSpansByBlockID ?? [:],
            containerIDs: Set((document?.containerChildBlocksByBlockID ?? [:]).keys)
        ))
    }

    static func splittingStandaloneVideos(_ segments: [ThreadMarkdownRenderSegment]) -> [ThreadMarkdownRenderSegment] {
        var result: [ThreadMarkdownRenderSegment] = []
        result.reserveCapacity(segments.count)
        for segment in segments {
            guard case .proseGroup(let groupID, let entries) = segment else {
                result.append(segment)
                continue
            }
            var buffer: [ThreadMarkdownProseEntry] = []
            var splitIndex = 0
            func flushBuffer() {
                guard !buffer.isEmpty else { return }
                let id = splitIndex == 0 ? groupID : "\(groupID)-v\(splitIndex)"
                result.append(.proseGroup(id: id, entries: buffer))
                buffer.removeAll(keepingCapacity: true)
                splitIndex += 1
            }
            for entry in entries {
                if case .block(.paragraph(let blockID, let text)) = entry,
                   let video = ThreadMarkdownStandaloneVideoParser.video(in: text)
                {
                    flushBuffer()
                    result.append(.images(id: "video-\(blockID)", images: [video]))
                } else {
                    buffer.append(entry)
                }
            }
            flushBuffer()
        }
        return result
    }
}

/// Computes synchronized per-column widths across header + rows with CJK full-width measurement (`P0-05`),
/// eliminating unsynchronized per-row staircase columns in Markdown tables.
public enum MarkdownTableColumnLayout {
    public static let minColumnWidth: CGFloat = 96
    public static let maxColumnWidth: CGFloat = 220
    /// The cell text size the widths are measured for.
    static let designCellSize: CGFloat = 13

    public static func columnWidths(headers: [String], rows: [[String]]) -> [CGFloat] {
        displayedColumnWidths(
            headers: headers.map { MarkdownTableCellLineBreaks.normalized($0) },
            rows: rows.map { $0.map { MarkdownTableCellLineBreaks.normalized($0) } }
        )
    }

    /// Widths for cells as they are drawn, their line breaks already in place, in text of `cellSize`.
    static func displayedColumnWidths(headers: [String], rows: [[String]], cellSize: CGFloat = designCellSize) -> [CGFloat] {
        guard !headers.isEmpty else { return [] }
        var widths = headers.map { estimateWidth($0, isHeader: true) }
        for row in rows {
            for col in 0..<headers.count {
                let text = col < row.count ? row[col] : ""
                let w = estimateWidth(text, isHeader: false)
                if w > widths[col] {
                    widths[col] = w
                }
            }
        }
        return widths.map { min(maxColumnWidth, max(minColumnWidth, $0)) * cellSize / designCellSize }
    }

    /// A cell needs the width of its longest line.
    private static func estimateWidth(_ raw: String, isHeader: Bool) -> CGFloat {
        raw.split(separator: "\n", omittingEmptySubsequences: false)
            .map { estimateLineWidth($0, isHeader: isHeader) }
            .max() ?? 0
    }

    private static func estimateLineWidth(_ raw: Substring, isHeader: Bool) -> CGFloat {
        // Strip common inline markdown wrappers for visual width estimation.
        let stripped = raw
            .replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "__", with: "")
            .replacingOccurrences(of: "`", with: "")
        var units: CGFloat = 0
        for scalar in stripped.unicodeScalars {
            let v = scalar.value
            let isWide = (0x1100...0x11FF).contains(v)
                || (0x3000...0x30FF).contains(v)
                || (0x3130...0x318F).contains(v)
                || (0x4E00...0x9FFF).contains(v)
                || (0xAC00...0xD7AF).contains(v)
                || (0xFF00...0xFFEF).contains(v)
            units += isWide ? 14.0 : 8.0
        }
        let padding: CGFloat = isHeader ? 28 : 24
        return ceil(units + padding)
    }
}

/// `<br>`, `<br/>` and `<br />` (any case) are how a table cell breaks a line, since a pipe table's row is one line of
/// source. Code keeps them as text.
enum MarkdownTableCellLineBreaks {
    static func contains(_ text: String) -> Bool {
        text.range(of: "<br", options: .caseInsensitive) != nil
    }

    /// Cell source with its break tags turned into newlines, except inside backtick code spans.
    static func normalized(_ source: String) -> String {
        guard contains(source) else { return source }
        guard source.contains("`") else { return breakingLines(source) }
        var result = "", plain = ""
        var rest = Substring(source)
        while let tick = rest.firstIndex(of: "`") {
            plain += rest[..<tick]
            let opening = rest[tick...].prefix { $0 == "`" }
            let afterOpening = rest[opening.endIndex...]
            // A code span closes at the next run of exactly as many backticks; without one the backticks are text.
            if let closing = closingRun(in: afterOpening, length: opening.count) {
                result += breakingLines(plain) + rest[tick..<closing]
                plain = ""
                rest = rest[closing...]
            } else {
                plain += opening
                rest = afterOpening
            }
        }
        return result + breakingLines(plain + rest)
    }

    /// The same for parsed cells, where code is already its own span.
    static func normalized(_ spans: [MarkdownInlineSpan]) -> [MarkdownInlineSpan] {
        spans.map { span in
            switch span {
            case .text(let value): .text(breakingLines(value))
            case .bold(let value): .bold(breakingLines(value))
            case .italic(let value): .italic(breakingLines(value))
            case .boldItalic(let value): .boldItalic(breakingLines(value))
            case .strikethrough(let value): .strikethrough(breakingLines(value))
            case .link(let label, let urlString): .link(label: breakingLines(label), urlString: urlString)
            case .boldLink(let label, let urlString): .boldLink(label: breakingLines(label), urlString: urlString)
            case .inlineCode, .inlineMath, .threadReference: span
            }
        }
    }

    /// The spans a cell draws, or nil when it has no break tag and the caller's own cached text stands.
    static func spans(source: String, parsed: [MarkdownInlineSpan]?) -> [MarkdownInlineSpan]? {
        guard contains(source) else { return nil }
        return normalized(parsed ?? RustRichMarkdownBridge.parseInlineSpansCached(source))
    }

    /// A cell's text as drawn. Text from the Rust core has lost its backticks, so only the spans know what is code there.
    static func displayText(source: String, parsed: [MarkdownInlineSpan]?) -> String {
        guard contains(source) else { return source }
        guard let parsed else { return normalized(source) }
        return normalized(parsed).map { span in
            switch span {
            case .text(let value), .bold(let value), .italic(let value), .boldItalic(let value), .strikethrough(let value),
                 .inlineCode(let value), .inlineMath(let value): value
            case .link(let label, _), .boldLink(let label, _), .threadReference(let label, _): label
            }
        }.joined()
    }

    private static func closingRun(in text: Substring, length: Int) -> String.Index? {
        var rest = text
        while let tick = rest.firstIndex(of: "`") {
            let run = rest[tick...].prefix { $0 == "`" }
            if run.count == length { return run.endIndex }
            rest = rest[run.endIndex...]
        }
        return nil
    }

    private static func breakingLines(_ text: String) -> String {
        guard contains(text) else { return text }
        return text.replacingOccurrences(
            of: #"[ \t]*<br\s*/?>[ \t]*"#, with: "\n", options: [.regularExpression, .caseInsensitive]
        )
    }
}

/// A quote that holds a list, code or another block: the surface the text view draws behind a plain quote, with its content
/// as blocks. Interactive cards are not drawn in quotes, so a quoted fence of one stays code.
private struct MarkdownQuoteContainerView: View {
    @Environment(\.goatPalette) private var palette
    let document: RustRichMarkdownParsedDocument
    let alert: RustGithubAlertKind?
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 4) {
            if let alert {
                Text(alert.label)
                    .goatScaledFont(size: 12, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
            }
            ThreadMarkdownRendererView(
                parsedDocument: document,
                isMutedProse: true,
                insideBorderedSurface: true,
                onOpenThreadReference: onOpenThreadReference
            )
            .insideFold(budget: .none, isStreaming: false)
        }
        .padding(.vertical, ThreadRNFeedStyle.blockquoteVerticalPadding)
        .padding(.horizontal, ThreadRNFeedStyle.blockquoteHorizontalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(insideBorderedSurface ? palette.card.color : ThreadRNFeedStyle.blockquoteBg(for: palette).color)
        .clipShape(shape)
        .overlay(
            shape.strokeBorder(
                insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color,
                lineWidth: ThreadRNFeedStyle.blockquoteBorderWidth
            )
        )
    }
}

/// Collapsible `<details><summary>...</summary>...</details>` fold view (`P0-04`).
private struct MarkdownDetailsFoldView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let summary: String
    let summarySpans: [MarkdownInlineSpan]?
    let bodyMarkdown: String
    let childDocument: RustRichMarkdownParsedDocument?
    let genUiBudget: GenUiBudget
    let isStreaming: Bool
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?
    @State private var isExpanded: Bool

    init(
        summary: String,
        summarySpans: [MarkdownInlineSpan]? = nil,
        bodyMarkdown: String,
        childDocument: RustRichMarkdownParsedDocument? = nil,
        genUiBudget: GenUiBudget,
        isStreaming: Bool,
        initiallyOpen: Bool,
        insideBorderedSurface: Bool,
        onOpenThreadReference: ((String) -> Void)?
    ) {
        self.summary = summary
        self.summarySpans = summarySpans
        self.bodyMarkdown = bodyMarkdown
        self.childDocument = childDocument
        self.genUiBudget = genUiBudget
        self.isStreaming = isStreaming
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        _isExpanded = State(initialValue: initiallyOpen)
    }

    var body: some View {
        let metrics = GoatReadingPreferences.shared.metrics(for: dynamicTypeSize)
        VStack(alignment: .leading, spacing: 8) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                        .goatScaledFont(size: 12, weight: .semibold)
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(minWidth: 14)
                    ThreadInlineProseView(
                        source: summary,
                        precomputedSpans: summarySpans,
                        baseFont: .system(size: metrics.pointSize(15), weight: .semibold),
                        baseColor: palette.foreground.color,
                        lineSpacing: 2,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                if let childDocument, !childDocument.blocks.isEmpty {
                    Divider().overlay(palette.hairlineColor)
                    ThreadMarkdownRendererView(
                        parsedDocument: childDocument,
                        isMutedProse: false,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .insideFold(budget: genUiBudget, isStreaming: isStreaming)
                } else if !bodyMarkdown.isEmpty {
                    Divider().overlay(palette.hairlineColor)
                    ThreadMarkdownRendererView(
                        markdown: bodyMarkdown,
                        isMutedProse: false,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .insideFold(budget: genUiBudget, isStreaming: isStreaming)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(insideBorderedSurface ? palette.screen.color : palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Horizontally scrollable bounded GFM table with synchronized per-column widths & GFM column alignment (`P0-05`).
private struct ThreadMarkdownTableView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.openURL) private var parentOpenURL
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let headers: [String]
    let alignments: [MarkdownTableAlignment]
    let rows: [[String]]
    let precomputedCellSpans: RustRichTableCellSpans?
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
    }

    private func swiftUIAlignment(for colIndex: Int) -> Alignment {
        guard colIndex < alignments.count else { return .leading }
        switch alignments[colIndex] {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    private func textAlignment(for colIndex: Int) -> TextAlignment {
        guard colIndex < alignments.count else { return .leading }
        switch alignments[colIndex] {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    private func headerSpans(_ column: Int) -> [MarkdownInlineSpan]? {
        guard let spans = precomputedCellSpans?.headerSpans, column < spans.count else { return nil }
        return spans[column]
    }

    private func rowSpans(_ row: Int, _ column: Int) -> [MarkdownInlineSpan]? {
        guard let spans = precomputedCellSpans?.rowSpans, row < spans.count, column < spans[row].count else { return nil }
        return spans[row][column]
    }

    private func headerStyles(_ column: Int) -> MarkdownSpanStyles? {
        guard let styles = precomputedCellSpans?.headerStyles, column < styles.count else { return nil }
        return styles[column]
    }

    private func rowStyles(_ row: Int, _ column: Int) -> MarkdownSpanStyles? {
        guard let styles = precomputedCellSpans?.rowStyles, row < styles.count, column < styles[row].count else { return nil }
        return styles[row][column]
    }

    private var cellSize: CGFloat {
        GoatReadingPreferences.shared.metrics(for: dynamicTypeSize).pointSize(MarkdownTableColumnLayout.designCellSize)
    }

    private func columnWidths(cellSize: CGFloat) -> [CGFloat] {
        MarkdownTableColumnLayout.displayedColumnWidths(
            headers: headers.enumerated().map { column, source in
                MarkdownTableCellLineBreaks.displayText(source: source, parsed: headerSpans(column))
            },
            rows: rows.enumerated().map { row, cells in
                cells.enumerated().map { column, source in
                    MarkdownTableCellLineBreaks.displayText(source: source, parsed: rowSpans(row, column))
                }
            },
            cellSize: cellSize
        )
    }

    private func cellText(
        _ source: String, parsed: [MarkdownInlineSpan]?, styles: MarkdownSpanStyles?, size: CGFloat, isHeader: Bool = false, width: CGFloat
    ) -> NativeInlineMathCellText {
        NativeInlineMathCellText(
            source: source, spans: MarkdownTableCellLineBreaks.spans(source: source, parsed: parsed) ?? parsed, styles: styles ?? [:],
            fontSize: size, isHeader: isHeader, width: width, canOpenFeedFile: openFeedFile != nil
        )
    }

    /// A lazy stack in a sideways scroll view reports the height of its first rows only, which hides lines and gives the
    /// feed a wrong height to scroll by. Only a table too large to build at once accepts that.
    private static let maxEagerCells = 400

    @ViewBuilder
    private func tableRows(widths: [CGFloat], cellSize: CGFloat) -> some View {
        HStack(alignment: .top, spacing: 0) {
            ForEach(Array(headers.enumerated()), id: \.offset) { colIndex, header in
                cellText(
                    header, parsed: headerSpans(colIndex), styles: headerStyles(colIndex), size: cellSize, isHeader: true, width: widths[colIndex]
                )
                .multilineTextAlignment(textAlignment(for: colIndex))
                .frame(width: widths[colIndex], alignment: swiftUIAlignment(for: colIndex))
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
            }
        }
        .background(insideBorderedSurface ? palette.screen.color : palette.groupedCard.color)

        ForEach(Array(rows.enumerated()), id: \.offset) { rowIndex, row in
            Divider().overlay(palette.border.color)
            HStack(alignment: .top, spacing: 0) {
                ForEach(0..<headers.count, id: \.self) { colIndex in
                    let cell = colIndex < row.count ? row[colIndex] : ""
                    cellText(
                        cell, parsed: rowSpans(rowIndex, colIndex), styles: rowStyles(rowIndex, colIndex), size: cellSize, width: widths[colIndex]
                    )
                    .multilineTextAlignment(textAlignment(for: colIndex))
                    .frame(width: widths[colIndex], alignment: swiftUIAlignment(for: colIndex))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .textSelection(.enabled)
                }
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            table
            if !staticRendering {
                MarkdownTableCopyMenu(
                    markdown: {
                        MarkdownTableClipboard.markdown(
                            headers: headers, alignments: alignments, rows: rows, spans: precomputedCellSpans
                        )
                    },
                    csv: { MarkdownTableClipboard.csv(headers: headers, rows: rows, spans: precomputedCellSpans) }
                )
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
    }

    @ViewBuilder
    private var table: some View {
        let totalCells = headers.count * (rows.count + 1)
        if headers.count > MarkdownBlockParser.maxTableColumns
            || rows.count > MarkdownBlockParser.maxTableRows
            || totalCells > MarkdownBlockParser.maxTableTotalCells
        {
            Text(InlineMarkScanner.strip((["| " + headers.joined(separator: " | ") + " |"] + rows.map { "| " + $0.joined(separator: " | ") + " |" }).joined(separator: "\n")))
                .goatScaledFont(size: ThreadRNFeedStyle.codeDesignSize, design: .monospaced)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        } else {
            let cornerRadius: CGFloat = insideBorderedSurface ? 8 : 10
            let cellSize = cellSize
            let widths = columnWidths(cellSize: cellSize)
            ScrollView(.horizontal, showsIndicators: false) {
                if totalCells <= Self.maxEagerCells {
                    VStack(alignment: .leading, spacing: 0) { tableRows(widths: widths, cellSize: cellSize) }
                } else {
                    LazyVStack(alignment: .leading, spacing: 0) { tableRows(widths: widths, cellSize: cellSize) }
                }
            }
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .strokeBorder(
                        insideBorderedSurface ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .environment(\.openURL, OpenURLAction { url in
                if case .file(let path, let line) = ThreadFeedLink.classify(url.absoluteString),
                   let openFeedFile
                {
                    openFeedFile(path, line)
                    return .handled
                }
                switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
                case .handledInternally: return .handled
                // `.systemAction` would skip the screen's own handler.
                case .fallbackToSystemURL(let link):
                    parentOpenURL(link)
                    return .handled
                case .discarded: return .discarded
                }
            })
        }
    }
}
