import SwiftUI
#if canImport(UIKit)
import UIKit
#endif
#if canImport(AppKit)
import AppKit
#endif

// Wave 12E-iOS inline review diff. RN NativeDiffView (PullRequestRouteScreen.tsx) shows the status
// code and +/- counts. It does not show a renamed file's old path or a truncation-reason caption.

private struct ReviewRenderedFile: Identifiable {
    let id: String
    let summary: DiffFileSummaryItem
    let fileAnnotations: [ReviewInlineAnnotation]
    let hunks: [ReviewRenderedHunk]
}

private struct ReviewRenderedHunk: Identifiable {
    let id: String
    let header: String
    let lines: [ReviewRenderedLine]
}

private struct ReviewRenderedLine: Identifiable {
    let index: Int
    let line: DiffLineItem
    let annotations: [ReviewInlineAnnotation]
    var id: Int { index }
}

/// The scrollable diff body. It has no `ScrollView`, `TextField` or `TextEditor`, so `ImageRenderer` can draw it.
public struct PRInlineReviewDiffContent: View {
    public static func fileAnchorID(for path: String) -> String { "pr-diff-file::\(path)" }
    public static func lineAnchorID(path: String, lineIndex: Int) -> String { "pr-diff-line::\(path)::\(lineIndex)" }

    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PRInlineReviewViewModel
    private let wordWrap: Bool
    private let collapsedPaths: Set<String>
    private let viewedPaths: Set<String>
    private let canToggleViewed: Bool
    private let onToggleCollapse: ((String) -> Void)?
    private let onToggleViewed: ((String) -> Void)?
    private let onTapLineOverride: ((String, Int) -> Void)?
    private let onOpenAnnotationOverride: ((ReviewInlineAnnotation) -> Void)?

    public init(
        viewModel: PRInlineReviewViewModel,
        wordWrap: Bool = true,
        collapsedPaths: Set<String> = [],
        viewedPaths: Set<String> = [],
        canToggleViewed: Bool = false,
        onToggleCollapse: ((String) -> Void)? = nil,
        onToggleViewed: ((String) -> Void)? = nil,
        onTapLineOverride: ((String, Int) -> Void)? = nil,
        onOpenAnnotationOverride: ((ReviewInlineAnnotation) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.wordWrap = wordWrap
        self.collapsedPaths = collapsedPaths
        self.viewedPaths = viewedPaths
        self.canToggleViewed = canToggleViewed
        self.onToggleCollapse = onToggleCollapse
        self.onToggleViewed = onToggleViewed
        self.onTapLineOverride = onTapLineOverride
        self.onOpenAnnotationOverride = onOpenAnnotationOverride
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            ForEach(renderedFiles) { file in
                fileBlock(file)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, GoatTokens.Layout.sectionSpacing)
    }

    /// Line indexes match `viewModel.lines(for:)`, which flattens hunk lines and skips hunk headers.
    private var renderedFiles: [ReviewRenderedFile] {
        viewModel.files.enumerated().map { offset, file in
            let path = file.summary.path
            let laidOut = viewModel.annotations(for: path)
            var lineIndex = 0
            let hunks = file.hunks.enumerated().map { hunkOffset, hunk -> ReviewRenderedHunk in
                let lines = hunk.lines.map { line -> ReviewRenderedLine in
                    let rendered = ReviewRenderedLine(
                        index: lineIndex,
                        line: line,
                        annotations: laidOut.byLineIndex[lineIndex] ?? []
                    )
                    lineIndex += 1
                    return rendered
                }
                let context = hunk.heading?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let header = context.isEmpty ? hunk.header : "\(hunk.header) \(context)"
                return ReviewRenderedHunk(id: "\(path)#\(hunkOffset)#\(hunk.id)", header: header, lines: lines)
            }
            return ReviewRenderedFile(
                id: "\(offset)#\(path)",
                summary: file.summary,
                fileAnnotations: laidOut.fileLevel,
                hunks: hunks
            )
        }
    }

    private func fileBlock(_ file: ReviewRenderedFile) -> some View {
        let isCollapsed = collapsedPaths.contains(file.summary.path)
        return VStack(alignment: .leading, spacing: 0) {
            fileHeader(file.summary, isCollapsed: isCollapsed)
            if !isCollapsed {
                ForEach(file.fileAnnotations) { annotation in
                    annotationBand(annotation)
                }
                ForEach(file.hunks) { hunk in
                    hunkBlock(path: file.summary.path, hunk: hunk)
                }
            }
        }
        .id(Self.fileAnchorID(for: file.summary.path))
    }

    private func fileHeader(_ summary: DiffFileSummaryItem, isCollapsed: Bool) -> some View {
        let isViewed = viewedPaths.contains(summary.path)
        return HStack(alignment: .center, spacing: 8) {
            if let onToggleCollapse {
                Button {
                    onToggleCollapse(summary.path)
                } label: {
                    fileHeaderIdentity(summary, showChevron: true, isCollapsed: isCollapsed)
                }
                .buttonStyle(.plain)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel(summary.path)
                .accessibilityHint(isCollapsed ? "Expand file diff" : "Collapse file diff")
            } else {
                fileHeaderIdentity(summary, showChevron: false, isCollapsed: false)
            }

            if canToggleViewed {
                Button {
                    onToggleViewed?(summary.path)
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: isViewed ? "checkmark.square.fill" : "square")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(isViewed ? palette.statusOnline.color : palette.iconMuted.color)
                        Text("Viewed")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(isViewed ? palette.foreground.color : palette.foregroundMuted.color)
                    }
                    .padding(.horizontal, 6)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isViewed ? "Viewed, \(summary.path)" : "Mark \(summary.path) as viewed")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        .background(palette.groupedCard.color)
    }

    private func fileHeaderIdentity(_ summary: DiffFileSummaryItem, showChevron: Bool, isCollapsed: Bool) -> some View {
        HStack(alignment: .center, spacing: 10) {
            if showChevron {
                Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 14)
            }

            Text(summary.status.shortCode)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(statusForeground(summary.status))
                .frame(width: 22, height: 22)
                .background(statusSurface(summary.status))
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))

            Text(summary.path)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 6)

            if summary.isBinary {
                // Same binary badge as DiffViewerComponents.swift file rows.
                Text("BIN")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
            } else {
                // +/- counts match DiffViewerComponents.swift file rows.
                HStack(spacing: 6) {
                    Text("+\(summary.additions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffAddForeground.color)
                        .goatTabularDigits()
                    Text("-\(summary.deletions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffRemoveForeground.color)
                        .goatTabularDigits()
                }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func hunkBlock(path: String, hunk: ReviewRenderedHunk) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(hunk.header)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.diffHunkForeground.color)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .padding(.horizontal, 10)
                .background(palette.diffHunkSurface.color)
            ForEach(hunk.lines) { line in
                lineBlock(path: path, rendered: line)
                    .id(Self.lineAnchorID(path: path, lineIndex: line.index))
            }
        }
    }

    private func lineBlock(path: String, rendered: ReviewRenderedLine) -> some View {
        let selected = viewModel.selectedLine == ReviewSelectedLine(path: path, lineIndex: rendered.index)
        return VStack(spacing: 0) {
            wrappedLineBody(rendered.line, selected: selected)
                .contentShape(Rectangle())
                .onTapGesture {
                    if let onTapLineOverride {
                        onTapLineOverride(path, rendered.index)
                    } else {
                        viewModel.tapLine(path: path, lineIndex: rendered.index)
                    }
                }
                .onLongPressGesture(minimumDuration: 0.45) {
                    viewModel.longPressLine(path: path, lineIndex: rendered.index)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isButton)
                .accessibilityAddTraits(selected ? .isSelected : AccessibilityTraits())
            if selected {
                selectedLineActions
            }
            ForEach(rendered.annotations) { annotation in
                annotationBand(annotation)
            }
        }
    }

    @ViewBuilder
    private func wrappedLineBody(_ line: DiffLineItem, selected: Bool) -> some View {
        if wordWrap {
            lineBody(line, selected: selected)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                lineBody(line, selected: selected)
                    .fixedSize(horizontal: true, vertical: false)
            }
            .background(lineBackground(line.kind))
        }
    }

    private func lineBody(_ line: DiffLineItem, selected: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            gutter(line.oldLine)
            gutter(line.newLine)
            Text("\(marker(line.kind))\(line.content)")
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(lineForeground(line.kind))
                .fixedSize(horizontal: !wordWrap, vertical: false)
                .frame(maxWidth: wordWrap ? .infinity : nil, alignment: .leading)
        }
        // Compact full-width rows like DiffViewerComponents.diffLineRow; the whole row is the tap target.
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .background(lineBackground(line.kind))
        .overlay(alignment: .leading) {
            if selected {
                Rectangle()
                    .fill(palette.primary.color.opacity(0.95))
                    .frame(width: 4)
                    .frame(maxHeight: .infinity)
            }
        }
    }

    private func gutter(_ number: Int?) -> some View {
        Text(number.map(String.init) ?? "")
            .font(GoatTokens.Typography.mono)
            .foregroundStyle(palette.foregroundMuted.color)
            .goatTabularDigits()
            .frame(width: 34, alignment: .trailing)
    }

    private var selectedLineActions: some View {
        ViewThatFits(in: .horizontal) {
            lineActionRow(stacked: false)
            lineActionRow(stacked: true)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .reviewFloatingGlass(cornerRadius: GoatTokens.Radius.card)
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }

    /// A no-newline row can be selected, but it is not a comment anchor.
    private var offerLineComment: Bool {
        guard viewModel.canCommentOnDiff, let selected = viewModel.selectedLine else { return false }
        let lines = viewModel.lines(for: selected.path)
        guard lines.indices.contains(selected.lineIndex) else { return false }
        return ReviewPosition.from(line: lines[selected.lineIndex]) != nil
    }

    @ViewBuilder
    private func lineActionRow(stacked: Bool) -> some View {
        if stacked {
            VStack(alignment: .leading, spacing: 8) {
                if offerLineComment {
                    GoatSecondaryButton(viewModel.lineCommentLabel) {
                        if let onTapLineOverride, let selected = viewModel.selectedLine {
                            onTapLineOverride(selected.path, selected.lineIndex)
                        } else {
                            viewModel.commentOnSelectedLine()
                        }
                    }
                }
                GoatSecondaryButton(PRReviewRules.copyLineTitle) {
                    copySelectedLine()
                }
            }
        } else {
            HStack(spacing: 8) {
                if offerLineComment {
                    GoatSecondaryButton(viewModel.lineCommentLabel) {
                        if let onTapLineOverride, let selected = viewModel.selectedLine {
                            onTapLineOverride(selected.path, selected.lineIndex)
                        } else {
                            viewModel.commentOnSelectedLine()
                        }
                    }
                }
                GoatSecondaryButton(PRReviewRules.copyLineTitle) {
                    copySelectedLine()
                }
                Spacer(minLength: 0)
            }
        }
    }

    private func annotationBand(_ annotation: ReviewInlineAnnotation) -> some View {
        Button {
            if let onOpenAnnotationOverride {
                onOpenAnnotationOverride(annotation)
            } else {
                viewModel.openAnnotation(annotation)
            }
        } label: {
            Text(annotationText(annotation))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 8)
                .background(palette.groupedCard.color)
        }
        .buttonStyle(.plain)
    }

    private func annotationText(_ annotation: ReviewInlineAnnotation) -> String {
        switch annotation {
        case .discussion(let thread):
            return ReviewDiscussionRules.annotationText(thread)
        case .draft(let draft):
            return ReviewDiscussionRules.draftAnnotationText(draft)
        }
    }

    private func copySelectedLine() {
        guard let text = viewModel.copySelectedLine() else { return }
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #endif
        #if canImport(AppKit)
        NSPasteboard.general.clearContents()
        _ = NSPasteboard.general.setString(text, forType: .string)
        #endif
    }

    /// Line prefixes match DiffViewerComponents.diffLineRow.
    private func marker(_ kind: DiffLineKind) -> String {
        switch kind {
        case .addition: return "+"
        case .deletion: return "-"
        case .context: return " "
        case .noNewline: return "\\"
        }
    }

    private func lineBackground(_ kind: DiffLineKind) -> Color {
        switch kind {
        case .addition: return palette.diffAddSurface.color
        case .deletion: return palette.diffRemoveSurface.color
        case .context: return palette.card.color
        case .noNewline: return palette.groupedCard.color
        }
    }

    private func lineForeground(_ kind: DiffLineKind) -> Color {
        switch kind {
        case .addition: return palette.diffAddForeground.color
        case .deletion: return palette.diffRemoveForeground.color
        case .context: return palette.foreground.color
        case .noNewline: return palette.foregroundMuted.color
        }
    }

    private func statusForeground(_ status: DiffFileStatus) -> Color {
        switch status {
        case .added: return palette.diffAddForeground.color
        case .deleted: return palette.diffRemoveForeground.color
        case .modified: return palette.focus.color
        case .renamed: return palette.warning.color
        case .binary: return palette.foregroundMuted.color
        }
    }

    private func statusSurface(_ status: DiffFileStatus) -> Color {
        switch status {
        case .added: return palette.diffAddSurface.color
        case .deleted: return palette.diffRemoveSurface.color
        case .modified: return palette.diffHunkSurface.color
        case .renamed: return palette.groupedCard.color
        case .binary: return palette.groupedCard.color
        }
    }
}
