import SwiftUI

/// Renders parsed review diff files, hunks, suppressed large/non-text cards, and interactive
/// tap/long-press comment lines honoring `codeWordBreak` (U5-03, U5-06, U5-07, U5-08).
struct ThreadReviewDiffContent: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: ThreadReviewViewModel
    let files: [ReviewRenderableFile]
    let onOpenCommentSheet: () -> Void

    var body: some View {
        ScrollViewReader { proxy in
            LazyVStack(alignment: .leading, spacing: 12) {
                Color.clear
                    .frame(height: 0)
                    .id("review-diff-top")

                ForEach(files) { file in
                    ReviewDiffFileSection(
                        file: file,
                        isExpanded: viewModel.isFileExpanded(file.id),
                        isViewed: viewModel.isFileViewed(file.id),
                        isLargeRevealed: viewModel.isLargeDiffRevealed(file.id),
                        isSelectedFile: viewModel.selectedFileID == file.id,
                        wordWrap: viewModel.wordWrap,
                        codeFontSize: viewModel.codeFontSize,
                        selectedLineIDs: viewModel.selectedLineIDs,
                        onToggleExpanded: { viewModel.toggleFileExpanded(file.id) },
                        onToggleViewed: { viewModel.toggleFileViewed(file.id) },
                        onRevealLargeDiff: { viewModel.revealLargeDiff(file.id) },
                        onTapLine: { lineIndex in
                            if viewModel.tapLine(file: file, lineIndex: lineIndex) {
                                onOpenCommentSheet()
                            }
                        },
                        onLongPressLine: { lineIndex in
                            viewModel.longPressLine(file: file, lineIndex: lineIndex)
                        }
                    )
                    .id(file.id)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            .padding(.bottom, viewModel.selectionActionTitle == nil ? 24 : 96)
            .onChange(of: viewModel.selectedFileID) { _, newFileID in
                withAnimation(.easeInOut(duration: 0.2)) {
                    proxy.scrollTo(newFileID ?? "review-diff-top", anchor: .top)
                }
            }
        }
    }
}

private struct ReviewDiffFileSection: View {
    @Environment(\.goatPalette) private var palette
    let file: ReviewRenderableFile
    let isExpanded: Bool
    let isViewed: Bool
    let isLargeRevealed: Bool
    let isSelectedFile: Bool
    let wordWrap: Bool
    let codeFontSize: CGFloat
    let selectedLineIDs: Set<String>
    let onToggleExpanded: () -> Void
    let onToggleViewed: () -> Void
    let onRevealLargeDiff: () -> Void
    let onTapLine: (Int) -> Void
    let onLongPressLine: (Int) -> Void

    private var indexedRows: [(row: ReviewRenderableRow, lineIndex: Int?)] {
        var lineCounter = 0
        return file.rows.map { row in
            switch row {
            case .hunk:
                return (row, nil)
            case .line:
                let idx = lineCounter
                lineCounter += 1
                return (row, idx)
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            headerButton

            if isExpanded {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)

                fileBody
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isSelectedFile ? palette.focus.color : palette.border.color,
                    lineWidth: GoatTokens.Layout.borderWidth
                )
        )
    }

    private var headerButton: some View {
        HStack(spacing: 4) {
            Button(action: onToggleExpanded) {
                HStack(spacing: 8) {
                    Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 16)

                    VStack(alignment: .leading, spacing: 2) {
                        Text(file.path)
                            .font(.system(size: 13, weight: .semibold, design: .monospaced))
                            .foregroundStyle(isViewed ? palette.foregroundMuted.color : palette.foreground.color)
                            .lineLimit(2)
                            .truncationMode(.middle)
                            .frame(maxWidth: .infinity, alignment: .leading)

                        if let previousPath = file.previousPath {
                            Text("Renamed from \(previousPath)")
                                .font(.system(size: 12, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                    }

                    HStack(spacing: 6) {
                        Text("+\(ThreadGitActionsLogic.formatDiffCount(file.additions))")
                            .font(.system(size: 12, weight: .semibold, design: .monospaced))
                            .foregroundStyle(palette.diffAddForeground.color)
                            .goatTabularDigits()
                        Text("-\(ThreadGitActionsLogic.formatDiffCount(file.deletions))")
                            .font(.system(size: 12, weight: .semibold, design: .monospaced))
                            .foregroundStyle(palette.diffRemoveForeground.color)
                            .goatTabularDigits()
                    }
                    .fixedSize(horizontal: true, vertical: false)
                }
                .padding(.leading, 12)
                .padding(.vertical, 11)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel("\(file.path), +\(file.additions) -\(file.deletions)")

            Button(action: onToggleViewed) {
                HStack(spacing: 4) {
                    Image(systemName: isViewed ? "checkmark.square.fill" : "square")
                        .font(.system(size: 14, weight: .medium))
                    Text("Viewed")
                        .font(.system(size: 12, weight: .medium))
                }
                .foregroundStyle(isViewed ? palette.focus.color : palette.foregroundMuted.color)
                .padding(.horizontal, 10)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(isViewed ? "Viewed, \(file.path)" : "Mark viewed, \(file.path)")
            .accessibilityAddTraits(isViewed ? .isSelected : [])
        }
    }

    @ViewBuilder
    private var fileBody: some View {
        switch file.previewState {
        case .suppressed(let reason, let title, let message, let actionLabel)
            where !(reason == .large && isLargeRevealed):
            VStack(alignment: .leading, spacing: 8) {
                Text(title)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if reason == .large, let actionLabel {
                    GoatSecondaryButton(actionLabel, action: onRevealLargeDiff)
                        .padding(.top, 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)

        default:
            if file.rows.isEmpty {
                Text("No diff lines to display.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
            } else if wordWrap {
                rowsStack(wrapped: true)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    rowsStack(wrapped: false)
                        .frame(minWidth: 320, alignment: .leading)
                }
            }
        }
    }

    private func rowsStack(wrapped: Bool) -> some View {
        let fontSize = max(GoatTypography.minimumPointSize, codeFontSize)
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(indexedRows, id: \.row.id) { entry in
                switch entry.row {
                case .hunk(let hunk):
                    hunkRowView(hunk, fontSize: fontSize)
                case .line(let line):
                    if let lineIndex = entry.lineIndex {
                        lineRowView(
                            line,
                            lineIndex: lineIndex,
                            wrapped: wrapped,
                            fontSize: fontSize
                        )
                    }
                }
            }
        }
    }

    private func hunkRowView(_ hunk: ReviewRenderableHunkRow, fontSize: CGFloat) -> some View {
        HStack(spacing: 8) {
            Text(hunk.header)
                .font(.system(size: fontSize, weight: .semibold, design: .monospaced))
                .foregroundStyle(palette.diffHunkForeground.color)
            if let context = hunk.context, !context.isEmpty {
                Text(context)
                    .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.diffHunkSurface.color)
    }

    private func lineRowView(
        _ line: ReviewRenderableLineRow,
        lineIndex: Int,
        wrapped: Bool,
        fontSize: CGFloat
    ) -> some View {
        let isSelected = selectedLineIDs.contains(line.id)
        return HStack(alignment: .top, spacing: 0) {
            Rectangle()
                .fill(changeBarColor(for: line.change, isSelected: isSelected))
                .frame(width: 3)

            Text(line.unifiedLineNumber.map(String.init) ?? "")
                .font(.system(size: max(12, fontSize - 1), weight: .regular, design: .monospaced))
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
                .frame(width: 40, alignment: .trailing)
                .padding(.trailing, 8)
                .padding(.vertical, 3)

            Text(line.changeMarker)
                .font(.system(size: fontSize, weight: .semibold, design: .monospaced))
                .foregroundStyle(markerColor(for: line.change))
                .frame(width: 14, alignment: .center)
                .padding(.vertical, 3)

            Text(line.content.isEmpty ? " " : line.content)
                .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(wrapped ? nil : 1)
                .fixedSize(horizontal: !wrapped, vertical: true)
                .frame(maxWidth: wrapped ? .infinity : nil, alignment: .leading)
                .padding(.trailing, 12)
                .padding(.vertical, 3)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(rowBackgroundColor(for: line.change, isSelected: isSelected))
        .contentShape(Rectangle())
        .onTapGesture { onTapLine(lineIndex) }
        .onLongPressGesture(minimumDuration: 0.35) { onLongPressLine(lineIndex) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
        .accessibilityHint("Tap to comment on this line, or long press to select a range.")
    }

    private func changeBarColor(for change: ReviewChangeKind, isSelected: Bool) -> Color {
        if isSelected { return palette.focus.color }
        switch change {
        case .add: return palette.diffAddForeground.color
        case .delete: return palette.diffRemoveForeground.color
        case .context: return Color.clear
        }
    }

    private func markerColor(for change: ReviewChangeKind) -> Color {
        switch change {
        case .add: return palette.diffAddForeground.color
        case .delete: return palette.diffRemoveForeground.color
        case .context: return palette.foregroundMuted.color
        }
    }

    private func rowBackgroundColor(for change: ReviewChangeKind, isSelected: Bool) -> Color {
        if isSelected { return palette.rowSelected.color }
        switch change {
        case .add: return palette.diffAddSurface.color
        case .delete: return palette.diffRemoveSurface.color
        case .context: return palette.card.color
        }
    }
}
