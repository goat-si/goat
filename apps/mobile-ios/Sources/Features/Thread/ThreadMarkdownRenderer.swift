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
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
        self.trailingFenceOpen = trailingFenceOpen
    }

    public var body: some View {
        let blocks = precomputedBlocks ?? MarkdownBlockParser.parseCached(markdown, preserveSoftBreaks: preserveSoftBreaks)
        let lastFenceOpen = precomputedBlocks == nil ? ThreadRichFenceRoute.endsInsideOpenFence(markdown) : trailingFenceOpen
        let lastBlockID = blocks.last?.id
        let proseColor = isMutedProse ? palette.foregroundMuted.color : palette.foreground.color
        // One GenUI budget for the message, in document order (RN assistantMarkdownGenUi.ts). A settled message is final
        // even when its last fence never closed (RN isFinal = closed || !streaming).
        let genUiPlan = genUiHost == nil || !GenUiBlockPlan.mayHoldCards(blocks) ? nil
            : GenUiBlockPlan(blocks: blocks, lastBlockOpen: precomputedBlocks != nil && trailingFenceOpen)

        VStack(alignment: .leading, spacing: 8) {
            ForEach(blocks) { block in
                switch block {
                case .heading(_, let level, let text):
                    let font = ThreadInlineMarkdownRenderer.headingFont(for: level)
                    ThreadInlineProseView(
                        source: text,
                        baseFont: font,
                        baseColor: proseColor,
                        lineSpacing: 3,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .padding(.top, level <= 2 ? 4 : 2)
                    .accessibilityAddTraits(.isHeader)

                case .paragraph(_, let text):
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
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }

                case .bulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("•")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ThreadInlineProseView(
                                    source: item,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedBulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text(item.indentLevel % 2 == 0 ? "•" : "◦")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ThreadInlineProseView(
                                    source: item.text,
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

                case .orderedList(_, let startIndex, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("\(startIndex + offset).")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedOrderedList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("\(item.number).")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item.text,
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

                case .blockquote(_, let text):
                    // 1:1 RN FeedTextView.setQuoteStyle: 8pt radius, subtle 1pt uniform border/fill, 8pt x 10pt inset (zero left bar)
                    ThreadInlineProseView(
                        source: text,
                        baseFont: ThreadRNFeedStyle.bodyFont,
                        baseColor: palette.foregroundMuted.color,
                        lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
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

                case .table(_, let headers, let rows):
                    ThreadMarkdownTableView(
                        headers: headers,
                        rows: rows,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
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

/// Horizontally scrollable bounded GFM table (`DESIGN.md §9`, `>= 12pt` reading floor, sparse rows, `LazyVStack`).
private struct ThreadMarkdownTableView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    let headers: [String]
    let rows: [[String]]
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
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
            ScrollView(.horizontal, showsIndicators: false) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .top, spacing: 0) {
                        ForEach(Array(headers.enumerated()), id: \.offset) { _, header in
                            Text(
                                ThreadInlineMarkdownRenderer.attributedString(
                                    for: header,
                                    palette: palette,
                                    baseFont: Font.system(size: 13, weight: .semibold),
                                    baseColor: palette.foreground.color
                                )
                            )
                            .frame(minWidth: 96, maxWidth: 220, alignment: .leading)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 8)
                        }
                    }
                    .background(insideBorderedSurface ? palette.screen.color : palette.groupedCard.color)

                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        Divider().overlay(palette.border.color)
                        HStack(alignment: .top, spacing: 0) {
                            ForEach(0..<headers.count, id: \.self) { colIndex in
                                let cell = colIndex < row.count ? row[colIndex] : ""
                                Text(
                                    ThreadInlineMarkdownRenderer.attributedString(
                                        for: cell,
                                        palette: palette,
                                        baseFont: GoatTokens.Typography.caption,
                                        baseColor: palette.foreground.color
                                    )
                                )
                                .frame(minWidth: 96, maxWidth: 220, alignment: .leading)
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
                switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
                case .handledInternally: .handled
                case .fallbackToSystemURL: .systemAction
                case .discarded: .discarded
                }
            })
        }
    }
}
