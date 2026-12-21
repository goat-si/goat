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
        onOpenThreadReference: ((String) -> Void)? = nil,
        trailingFenceOpen: Bool? = nil
    ) {
        self.markdown = ""
        self.precomputedBlocks = parsedDocument.blocks
        self.precomputedDocument = parsedDocument
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        self.trailingFenceOpen = trailingFenceOpen ?? parsedDocument.trailingFenceOpen
    }

    public var body: some View {
        let rustDoc: RustRichMarkdownParsedDocument? = precomputedDocument
            ?? (precomputedBlocks == nil
                ? RustRichMarkdownBridge.parseDocumentCached(markdown, preserveSoftBreaks: preserveSoftBreaks)
                : nil)
        let blocks = precomputedBlocks ?? rustDoc?.blocks ?? []
        let lastFenceOpen = precomputedBlocks == nil ? (rustDoc?.trailingFenceOpen ?? false) : trailingFenceOpen
        let lastBlockID = blocks.last?.id
        let proseColor = isMutedProse ? palette.foregroundMuted.color : palette.foreground.color
        // One GenUI budget for the message, in document order (RN assistantMarkdownGenUi.ts). A settled message is final
        // even when its last fence never closed (RN isFinal = closed || !streaming).
        let genUiPlan = genUiHost == nil || !GenUiBlockPlan.mayHoldCards(blocks) ? nil
            : GenUiBlockPlan(blocks: blocks, lastBlockOpen: precomputedBlocks != nil && trailingFenceOpen)
        let tableAlignmentsByBlockID: [Int: [MarkdownTableAlignment]] = rustDoc?.tableAlignmentsByBlockID ?? [:]

        VStack(alignment: .leading, spacing: 8) {
            ForEach(blocks) { block in
                switch block {
                case .heading(let id, let level, let text):
                    let font = ThreadInlineMarkdownRenderer.headingFont(for: level)
                    ThreadInlineProseView(
                        source: text,
                        precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                        baseFont: font,
                        baseColor: proseColor,
                        lineSpacing: 3,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .padding(.top, level <= 2 ? 4 : 2)
                    .accessibilityAddTraits(.isHeader)

                case .paragraph(let id, let text):
                    if let images = ThreadMarkdownImage.imagesOnly(in: text) {
                        ThreadMarkdownImageGallery(images: images)
                    } else if let segments = ThreadArtifactTemplate.segments(in: text) {
                        // RN splits artifact templates out as cards (AssistantMarkdownBlocks.tsx:186-196).
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(segments.enumerated()), id: \.offset) { _, segment in
                                switch segment {
                                case .template(let template):
                                    ThreadArtifactTemplateCard(template: template)
                                case .markdown(let markdown):
                                    ThreadInlineProseView(
                                        source: markdown, baseFont: ThreadRNFeedStyle.bodyFont, baseColor: proseColor,
                                        lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, insideBorderedSurface: insideBorderedSurface,
                                        onOpenThreadReference: onOpenThreadReference
                                    )
                                }
                            }
                        }
                    } else {
                        ThreadInlineProseView(
                            source: text,
                            precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }

                case .bulletList(let id, let items):
                    let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("•")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ThreadInlineProseView(
                                    source: item,
                                    precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedBulletList(let id, let items):
                    let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                    let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil }
                                ?? (item.indentLevel % 2 == 0 ? "•" : "◦")
                            HStack(alignment: .top, spacing: 6) {
                                Text(marker)
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item.text,
                                    precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                            .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                        }
                    }

                case .orderedList(let id, let startIndex, let items):
                    let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("\(startIndex + offset).")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item,
                                    precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedOrderedList(let id, let items):
                    let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                    let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            let fallbackMarker = item.number > 0
                                ? "\(item.number)."
                                : (item.indentLevel % 2 == 0 ? "•" : "◦")
                            let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil }
                                ?? fallbackMarker
                            HStack(alignment: .top, spacing: 6) {
                                Text(marker)
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item.text,
                                    precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                            .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                        }
                    }

                case .blockquote(let id, let text):
                    // 1:1 RN FeedTextView.setQuoteStyle: 8pt radius, subtle 1pt uniform border/fill, 8pt x 10pt inset (zero left bar)
                    VStack(alignment: .leading, spacing: 4) {
                        if let alert = rustDoc?.blockquoteAlertByBlockID[id] {
                            Text(alert.label)
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.foreground.color)
                        }
                        ThreadInlineProseView(
                            source: text,
                            precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: palette.foregroundMuted.color,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: true,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }
                    .padding(.vertical, ThreadRNFeedStyle.blockquoteVerticalPadding)
                    .padding(.horizontal, ThreadRNFeedStyle.blockquoteHorizontalPadding)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        insideBorderedSurface
                            ? palette.card.color
                            : ThreadRNFeedStyle.blockquoteBg(for: palette).color
                    )
                    .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous)
                            .strokeBorder(
                                insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color,
                                lineWidth: ThreadRNFeedStyle.blockquoteBorderWidth
                            )
                    )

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
                            insideBorderedSurface: insideBorderedSurface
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
                        return RustRichMarkdownParsedDocument(
                            blocks: childBlocks,
                            tableAlignmentsByBlockID: doc.tableAlignmentsByBlockID,
                            inlineSpansByBlockID: doc.inlineSpansByBlockID,
                            listItemSpansByBlockID: doc.listItemSpansByBlockID,
                            listItemMarkersByBlockID: doc.listItemMarkersByBlockID,
                            tableCellSpansByBlockID: doc.tableCellSpansByBlockID,
                            detailsChildBlocksByBlockID: doc.detailsChildBlocksByBlockID,
                            blockquoteAlertByBlockID: doc.blockquoteAlertByBlockID,
                            trailingFenceOpen: false
                        )
                    }
                    MarkdownDetailsFoldView(
                        summary: summary,
                        summarySpans: rustDoc?.inlineSpansByBlockID[id],
                        bodyMarkdown: body,
                        childDocument: childDocument,
                        initiallyOpen: initiallyOpen,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )

                case .mathBlock(_, let latex):
                    MarkdownMathBlockView(
                        latex: latex,
                        insideBorderedSurface: insideBorderedSurface
                    )

                case .horizontalRule(_):
                    Divider()
                        .overlay(palette.border.color)
                        .padding(.vertical, 4)
                }
            }
        }
    }
}

/// Computes synchronized per-column widths across header + rows with CJK full-width measurement (`P0-05`),
/// eliminating unsynchronized per-row staircase columns in Markdown tables.
public enum MarkdownTableColumnLayout {
    public static let minColumnWidth: CGFloat = 96
    public static let maxColumnWidth: CGFloat = 220

    public static func columnWidths(headers: [String], rows: [[String]]) -> [CGFloat] {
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
        return widths.map { min(maxColumnWidth, max(minColumnWidth, $0)) }
    }

    private static func estimateWidth(_ raw: String, isHeader: Bool) -> CGFloat {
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

/// Collapsible `<details><summary>...</summary>...</details>` fold view (`P0-04`).
private struct MarkdownDetailsFoldView: View {
    @Environment(\.goatPalette) private var palette
    let summary: String
    let summarySpans: [MarkdownInlineSpan]?
    let bodyMarkdown: String
    let childDocument: RustRichMarkdownParsedDocument?
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?
    @State private var isExpanded: Bool

    init(
        summary: String,
        summarySpans: [MarkdownInlineSpan]? = nil,
        bodyMarkdown: String,
        childDocument: RustRichMarkdownParsedDocument? = nil,
        initiallyOpen: Bool,
        insideBorderedSurface: Bool,
        onOpenThreadReference: ((String) -> Void)?
    ) {
        self.summary = summary
        self.summarySpans = summarySpans
        self.bodyMarkdown = bodyMarkdown
        self.childDocument = childDocument
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        _isExpanded = State(initialValue: initiallyOpen)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 14)
                    ThreadInlineProseView(
                        source: summary,
                        precomputedSpans: summarySpans,
                        baseFont: GoatTokens.Typography.sectionTitle,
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
                } else if !bodyMarkdown.isEmpty {
                    Divider().overlay(palette.hairlineColor)
                    ThreadMarkdownRendererView(
                        markdown: bodyMarkdown,
                        isMutedProse: false,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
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

/// Display LaTeX math block (`$$...$$` / `\[...\]`) (`P0-04`).
private struct MarkdownMathBlockView: View {
    @Environment(\.goatPalette) private var palette
    let latex: String
    let insideBorderedSurface: Bool

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(latex)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(insideBorderedSurface ? palette.screen.color : palette.recessedTray.color)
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
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    @Environment(\.goatOpenFeedFile) private var openFeedFile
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

    var body: some View {
        let totalCells = headers.count * (rows.count + 1)
        if headers.count > MarkdownBlockParser.maxTableColumns
            || rows.count > MarkdownBlockParser.maxTableRows
            || totalCells > MarkdownBlockParser.maxTableTotalCells
        {
            Text((["| " + headers.joined(separator: " | ") + " |"] + rows.map { "| " + $0.joined(separator: " | ") + " |" }).joined(separator: "\n"))
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        } else {
            let cornerRadius: CGFloat = insideBorderedSurface ? 8 : 10
            let widths = MarkdownTableColumnLayout.columnWidths(headers: headers, rows: rows)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .top, spacing: 0) {
                        ForEach(Array(headers.enumerated()), id: \.offset) { colIndex, header in
                            let headerAttr: AttributedString = {
                                if let preSpans = precomputedCellSpans?.headerSpans, colIndex < preSpans.count {
                                    return ThreadInlineMarkdownRenderer.attributedString(
                                        from: preSpans[colIndex],
                                        palette: palette,
                                        baseFont: GoatTokens.Typography.caption.weight(.semibold),
                                        baseColor: palette.foreground.color,
                                        canOpenFeedFile: openFeedFile != nil
                                    )
                                }
                                return ThreadInlineMarkdownRenderer.attributedString(
                                    for: header,
                                    palette: palette,
                                    baseFont: GoatTokens.Typography.caption.weight(.semibold),
                                    baseColor: palette.foreground.color,
                                    canOpenFeedFile: openFeedFile != nil
                                )
                            }()
                            Text(headerAttr)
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
                                let cellAttr: AttributedString = {
                                    if let rowSpans = precomputedCellSpans?.rowSpans,
                                       rowIndex < rowSpans.count,
                                       colIndex < rowSpans[rowIndex].count
                                    {
                                        return ThreadInlineMarkdownRenderer.attributedString(
                                            from: rowSpans[rowIndex][colIndex],
                                            palette: palette,
                                            baseFont: GoatTokens.Typography.caption,
                                            baseColor: palette.foreground.color,
                                            canOpenFeedFile: openFeedFile != nil
                                        )
                                    }
                                    return ThreadInlineMarkdownRenderer.attributedString(
                                        for: cell,
                                        palette: palette,
                                        baseFont: GoatTokens.Typography.caption,
                                        baseColor: palette.foreground.color,
                                        canOpenFeedFile: openFeedFile != nil
                                    )
                                }()
                                Text(cellAttr)
                                .multilineTextAlignment(textAlignment(for: colIndex))
                                .frame(width: widths[colIndex], alignment: swiftUIAlignment(for: colIndex))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                                .textSelection(.enabled)
                            }
                        }
                    }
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
                case .fallbackToSystemURL: return .systemAction
                case .discarded: return .discarded
                }
            })
        }
    }
}
