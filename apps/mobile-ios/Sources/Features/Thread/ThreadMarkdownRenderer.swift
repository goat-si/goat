import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Renders parsed markdown blocks (headings, paragraphs, bullet lists, blockquotes,
/// and fenced code blocks with clipboard copy) in flat neutral surfaces.
public struct ThreadMarkdownRendererView: View {
    @Environment(\.goatPalette) private var palette
    public let markdown: String

    public init(markdown: String) {
        self.markdown = markdown
    }

    public var body: some View {
        let blocks = MarkdownBlockParser.parse(markdown)
        VStack(alignment: .leading, spacing: 8) {
            ForEach(blocks) { block in
                switch block {
                case .heading(_, let level, let text):
                    Text(text)
                        .font(level == 1 ? GoatTokens.Typography.headerTitle : GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                case .paragraph(_, let text):
                    Text(text)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                case .bulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("•")
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(item)
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foreground.color)
                                    .textSelection(.enabled)
                            }
                        }
                    }
                case .blockquote(_, let text):
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "quote.opening")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .padding(.top, 2)
                        Text(text)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textSelection(.enabled)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                case .codeBlock(_, let language, let code):
                    ThreadCodeBlockView(language: language, code: code)
                }
            }
        }
    }
}

public struct ThreadCodeBlockView: View {
    @Environment(\.goatPalette) private var palette
    public let language: String?
    public let code: String
    @State private var didCopy: Bool = false

    public init(language: String?, code: String) {
        self.language = language
        self.code = code
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language ?? "code")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Button {
                    copyToClipboard(code)
                    didCopy = true
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11, weight: .semibold))
                        Text(didCopy ? "Copied" : "Copy")
                            .font(GoatTokens.Typography.badge)
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy code block")
            }
            .padding(.leading, 12)
            .padding(.trailing, 4)
            .background(palette.groupedCard.color)

            Divider().overlay(palette.border.color)

            ScrollView(.horizontal, showsIndicators: false) {
                Text(code)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(12)
            }
        }
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// Renders a unified diff card with semantic addition/deletion highlighting and tabular line stats.
public struct ThreadDiffPreviewCard: View {
    @Environment(\.goatPalette) private var palette
    public let diff: ThreadDiffPreview
    @State private var isExpanded: Bool = true

    public init(diff: ThreadDiffPreview) {
        self.diff = diff
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(diff.filePath)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Text("+\(diff.additions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.statusOnline.color)
                        .goatTabularDigits()
                    Text("-\(diff.deletions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.danger.color)
                        .goatTabularDigits()
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                Divider().overlay(palette.border.color)
                ScrollView(.horizontal, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 2) {
                        let diffLines = diff.unifiedDiff.components(separatedBy: .newlines)
                        ForEach(Array(diffLines.enumerated()), id: \.offset) { _, line in
                            Text(line)
                                .font(GoatTokens.Typography.mono)
                                .foregroundStyle(lineColor(for: line))
                        }
                    }
                    .padding(10)
                }
            }
        }
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func lineColor(for line: String) -> Color {
        if line.hasPrefix("+") {
            return palette.statusOnline.color
        }
        if line.hasPrefix("-") {
            return palette.danger.color
        }
        if line.hasPrefix("@@") {
            return palette.focus.color
        }
        return palette.foregroundMuted.color
    }
}
