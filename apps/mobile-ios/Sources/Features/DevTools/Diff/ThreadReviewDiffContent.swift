import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Indexed diff line entry preserving each line's global `file.lineRows` index across hunk collapsing.
public struct ReviewDiffIndexedLine: Identifiable, Sendable, Equatable {
    public var id: String { line.id }
    public let line: ReviewRenderableLineRow
    public let lineIndex: Int

    public init(line: ReviewRenderableLineRow, lineIndex: Int) {
        self.line = line
        self.lineIndex = lineIndex
    }
}

/// One diff hunk (or leading orphan lines block) with its owned lines for per-hunk collapse & copy (`S2-P2-2`).
public struct ReviewDiffHunkGroup: Identifiable, Sendable, Equatable {
    public let id: String
    public let hunk: ReviewRenderableHunkRow?
    public let lines: [ReviewDiffIndexedLine]

    public init(id: String, hunk: ReviewRenderableHunkRow?, lines: [ReviewDiffIndexedLine]) {
        self.id = id
        self.hunk = hunk
        self.lines = lines
    }
}

/// Pure, testable diff grouping & unified copy formatting (`S2-P2-2`, matching Android `DiffViewerComponents.kt:335-382`).
public enum ThreadReviewDiffSectionHelper {
    public static func hunkGroups(for file: ReviewRenderableFile) -> [ReviewDiffHunkGroup] {
        var groups: [ReviewDiffHunkGroup] = []
        var currentHunk: ReviewRenderableHunkRow?
        var currentLines: [ReviewDiffIndexedLine] = []
        var lineCounter = 0

        func flush() {
            if let hunk = currentHunk {
                groups.append(ReviewDiffHunkGroup(id: hunk.id, hunk: hunk, lines: currentLines))
            } else if !currentLines.isEmpty {
                groups.append(ReviewDiffHunkGroup(id: "\(file.id)-preamble", hunk: nil, lines: currentLines))
            }
            currentHunk = nil
            currentLines = []
        }

        for row in file.rows {
            switch row {
            case .hunk(let hunk):
                flush()
                currentHunk = hunk
            case .line(let line):
                currentLines.append(ReviewDiffIndexedLine(line: line, lineIndex: lineCounter))
                lineCounter += 1
            }
        }
        flush()
        return groups
    }

    public static func formatHunkDiff(_ hunk: ReviewRenderableHunkRow, lines: [ReviewRenderableLineRow]) -> String {
        var parts: [String] = []
        if let context = hunk.context, !context.isEmpty {
            parts.append("\(hunk.header) \(context)")
        } else {
            parts.append(hunk.header)
        }
        for line in lines {
            parts.append("\(line.changeMarker)\(line.content)")
        }
        return parts.joined(separator: "\n")
    }

    public static func formatFileDiff(_ file: ReviewRenderableFile) -> String {
        var parts: [String] = [
            "--- a/\(file.previousPath ?? file.path)",
            "+++ b/\(file.path)",
        ]
        for group in hunkGroups(for: file) {
            if let hunk = group.hunk {
                parts.append(formatHunkDiff(hunk, lines: group.lines.map(\.line)))
            } else {
                for entry in group.lines {
                    parts.append("\(entry.line.changeMarker)\(entry.line.content)")
                }
            }
        }
        return parts.joined(separator: "\n")
    }
}

/// Renders parsed review diff files, hunks (with per-hunk collapse & copy + file diff copy),
/// suppressed large/non-text cards, and interactive tap/long-press comment lines honoring `codeWordBreak`.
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
                        },
                        hunkRequests: viewModel.hunkRequests(for: file),
                        runningHunkID: viewModel.hunkActions.runningHunkID,
                        isHunkActionBlocked: viewModel.hunkActions.isBusy,
                        onHunkAction: { request in Task { await viewModel.chooseHunkAction(request) } },
                        contextGaps: viewModel.contextGaps(for: file),
                        loadingGapKey: viewModel.contextModel.loadingGap,
                        contextError: viewModel.contextModel.errors[file.id],
                        onExpandContext: { gap, edge in
                            Task { await viewModel.expandContext(gap, edge: edge, file: file) }
                        },
                        isLoadingPatch: viewModel.isLoadingPatch(of: file),
                        patchError: viewModel.patchError(of: file),
                        onLoadPatch: { Task { await viewModel.loadPatch(of: file) } },
                        savedComments: viewModel.savedComments(in: file)
                    )
                    .id(file.id)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            .padding(.bottom, viewModel.selectionActionTitle == nil && viewModel.hunkActions.notice == nil ? 24 : 96)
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
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme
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
    let hunkRequests: [String: [ThreadReviewHunkRequest]]
    let runningHunkID: String?
    let isHunkActionBlocked: Bool
    let onHunkAction: (ThreadReviewHunkRequest) -> Void
    let contextGaps: [ThreadReviewContextGap]
    let loadingGapKey: String?
    let contextError: String?
    let onExpandContext: (ThreadReviewContextGap, ThreadReviewContextModel.Edge) -> Void
    let isLoadingPatch: Bool
    let patchError: String?
    let onLoadPatch: () -> Void
    let savedComments: ThreadReviewSavedComments.Placement

    @State private var collapsedHunkIDs: Set<String> = []
    @State private var copiedTargetID: String?
    @State private var copyResetTask: Task<Void, Never>?
    /// Rows drawn while lines do not wrap.
    @State private var rowLimit = ReviewDiffWindow.firstRows
    @State private var highlight = ReviewDiffHighlight()

    private var hunkGroups: [ReviewDiffHunkGroup] {
        ThreadReviewDiffSectionHelper.hunkGroups(for: file)
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKorean: Bool {
        GoatL10n.isKoreanLocale(effectiveLocale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            headerButton

            if isExpanded {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)

                ForEach(savedComments.fileLevel) { ReviewSavedCommentCard(comment: $0, locale: effectiveLocale) }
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
        .onDisappear { copyResetTask?.cancel() }
        .task(id: HighlightRequest(file: file, isShown: isExpanded && drawsRows)) {
            guard isExpanded, drawsRows else { return }
            // Colors of an earlier patch would sit on the wrong lines.
            highlight = ReviewDiffHighlightCache.shared.cached(file) ?? ReviewDiffHighlight()
            if let ready = await ReviewDiffHighlightCache.shared.highlight(file) { highlight = ready }
        }
    }

    private struct HighlightRequest: Equatable {
        let file: ReviewRenderableFile
        let isShown: Bool
    }

    private var drawsRows: Bool {
        switch file.previewState {
        case .render: true
        case .suppressed(let reason, _, _, _): reason == .large && isLargeRevealed
        }
    }

    private var headerButton: some View {
        let fileCopyID = "file:\(file.id)"
        let fileCopied = copiedTargetID == fileCopyID
        return HStack(spacing: 2) {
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
                            Text(GoatL10n.sourceText("Renamed from \(previousPath)", ko: "\(previousPath)에서 이름 변경", locale: effectiveLocale))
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

            if !file.rows.isEmpty {
                Button {
                    copyDiffText(ThreadReviewDiffSectionHelper.formatFileDiff(file), targetID: fileCopyID)
                } label: {
                    Image(systemName: fileCopied ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(fileCopied ? palette.focus.color : palette.foregroundMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(
                    fileCopied
                        ? (GoatL10n.sourceText("Copied", ko: "복사됨", locale: effectiveLocale))
                        : (GoatL10n.sourceText("Copy file diff, \(file.path)", ko: "\(file.path) diff 복사", locale: effectiveLocale))
                )
            }

            Button(action: onToggleViewed) {
                HStack(spacing: 4) {
                    Image(systemName: isViewed ? "checkmark.square.fill" : "square")
                        .font(.system(size: 14, weight: .medium))
                    Text(GoatL10n.sourceText("Viewed", ko: "확인함", locale: effectiveLocale))
                        .font(.system(size: 12, weight: isKorean ? .semibold : .medium))
                }
                .foregroundStyle(isViewed ? palette.focus.color : palette.foregroundMuted.color)
                .padding(.horizontal, 10)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(
                isViewed
                    ? (GoatL10n.sourceText("Viewed, \(file.path)", ko: "확인함, \(file.path)", locale: effectiveLocale))
                    : (GoatL10n.sourceText("Mark viewed, \(file.path)", ko: "확인 표시, \(file.path)", locale: effectiveLocale))
            )
            .accessibilityAddTraits(isViewed ? .isSelected : [])
        }
    }

    @ViewBuilder
    private var fileBody: some View {
        switch file.previewState {
        case .suppressed(.notLoaded, _, _, _):
            unreadFileBody
        case .suppressed(.tooLarge, _, _, _):
            missingPatchText(
                ThreadReviewSectionL10n.tooLargeTitle(locale: effectiveLocale),
                ThreadReviewSectionL10n.tooLargeMessage(locale: effectiveLocale)
            )
            .padding(14)
        case .suppressed(let reason, let title, let message, let actionLabel)
            where !(reason == .large && isLargeRevealed):
            let displayTitle = reason == .nonText ? GoatL10n.sourceText("Non-text file") : reason == .large ? GoatL10n.sourceText("Large diff") : title
            let displayMessage = reason == .nonText
                ? GoatL10n.sourceText("Diff preview is not available for this file format.")
                : reason == .large ? GoatL10n.sourceText("Large diffs are not rendered by default.") : message
            let displayAction = reason == .large && actionLabel != nil ? GoatL10n.sourceText("Load diff") : actionLabel
            VStack(alignment: .leading, spacing: 8) {
                Text(displayTitle)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(displayMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if reason == .large, let displayAction {
                    GoatSecondaryButton(displayAction, action: onRevealLargeDiff)
                        .padding(.top, 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)

        default:
            if file.rows.isEmpty {
                Text(GoatL10n.sourceText("No diff lines to display.", ko: "표시할 변경 내용이 없습니다.", locale: effectiveLocale))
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

    private var unreadFileBody: some View {
        VStack(alignment: .leading, spacing: 8) {
            missingPatchText(
                ThreadReviewSectionL10n.notLoadedTitle(locale: effectiveLocale),
                patchError ?? ThreadReviewSectionL10n.notLoadedMessage(locale: effectiveLocale)
            )
            GoatSecondaryButton(
                isLoadingPatch
                    ? ThreadReviewSectionL10n.loadingDiff(locale: effectiveLocale)
                    : ThreadReviewSectionL10n.loadDiff(locale: effectiveLocale),
                action: onLoadPatch
            )
            .disabled(isLoadingPatch)
            .padding(.top, 2)
        }
        .padding(14)
    }

    private func missingPatchText(_ title: String, _ message: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(ThreadReviewHunkL10n.displayedError(message, locale: effectiveLocale))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func rowsStack(wrapped: Bool) -> some View {
        let fontSize = max(GoatTypography.minimumPointSize, codeFontSize)
        let entries = ReviewDiffEntry.entries(of: hunkGroups, collapsed: collapsedHunkIDs, gaps: Set(contextGaps.map(\.id)))
        let shown = ReviewDiffWindow.shown(entries.count, limit: rowLimit, wrapped: wrapped)
        return LazyVStack(alignment: .leading, spacing: 0) {
            if let contextError {
                Text(ThreadReviewHunkL10n.displayedError(contextError, locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(12)
            }
            ForEach(entries.prefix(shown)) { entryView($0, wrapped: wrapped, fontSize: fontSize) }
            if shown < entries.count {
                ReviewDiffMoreRow(remaining: entries.count - shown, locale: effectiveLocale) { rowLimit += ReviewDiffWindow.step }
            }
        }
    }

    @ViewBuilder
    private func entryView(_ entry: ReviewDiffEntry, wrapped: Bool, fontSize: CGFloat) -> some View {
        switch entry {
        case .gap(let index):
            contextGapView(index, wrapped: wrapped, fontSize: fontSize)
        case .hunk(let group, let isCollapsed):
            if let hunk = group.hunk {
                hunkRowView(hunk, lines: group.lines, isCollapsed: isCollapsed, wrapped: wrapped, fontSize: fontSize)
            }
        case .line(let entry):
            lineRowView(entry.line, lineIndex: entry.lineIndex, wrapped: wrapped, fontSize: fontSize)
            ForEach(savedComments.byLineIndex[entry.lineIndex] ?? []) {
                ReviewSavedCommentCard(comment: $0, locale: effectiveLocale, fillsScrollView: !wrapped)
            }
        }
    }

    /// Unchanged lines around a hunk. They take no comments: a comment points at a line of the diff itself.
    @ViewBuilder
    private func contextGapView(_ index: Int, wrapped: Bool, fontSize: CGFloat) -> some View {
        if let gap = contextGaps.first(where: { $0.id == index }) {
            ForEach(gap.above) { line in
                lineContent(line, isSelected: false, wrapped: wrapped, fontSize: fontSize)
                    .accessibilityElement(children: .combine)
            }
            if gap.hidden != 0 {
                ReviewContextGapRow(
                    gap: gap,
                    isLoading: loadingGapKey == ThreadReviewContextModel.gapKey(file.id, gap.id),
                    isBlocked: loadingGapKey != nil,
                    locale: effectiveLocale,
                    onExpand: { onExpandContext(gap, $0) }
                )
            }
            ForEach(gap.below) { line in
                lineContent(line, isSelected: false, wrapped: wrapped, fontSize: fontSize)
                    .accessibilityElement(children: .combine)
            }
        }
    }

    private func hunkRowView(
        _ hunk: ReviewRenderableHunkRow,
        lines: [ReviewDiffIndexedLine],
        isCollapsed: Bool,
        wrapped: Bool,
        fontSize: CGFloat
    ) -> some View {
        let hunkCopyID = "hunk:\(hunk.id)"
        let hunkCopied = copiedTargetID == hunkCopyID
        return HStack(spacing: 4) {
            Button {
                if isCollapsed {
                    collapsedHunkIDs.remove(hunk.id)
                } else {
                    collapsedHunkIDs.insert(hunk.id)
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.diffHunkForeground.color)
                        .frame(width: 16)
                    Text(hunk.header)
                        .font(.system(size: fontSize, weight: .semibold, design: .monospaced))
                        .foregroundStyle(palette.diffHunkForeground.color)
                    if let context = hunk.context, !context.isEmpty {
                        Text(context)
                            .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    if wrapped {
                        Spacer(minLength: 8)
                    }
                }
                .padding(.leading, 10)
                .padding(.trailing, wrapped ? 0 : 4)
                .padding(.vertical, 6)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(hunk.header)
            .accessibilityValue(isCollapsed ? (GoatL10n.sourceText("Collapsed", ko: "접힘", locale: effectiveLocale)) : (GoatL10n.sourceText("Expanded", ko: "펼쳐짐", locale: effectiveLocale)))

            Button {
                copyDiffText(ThreadReviewDiffSectionHelper.formatHunkDiff(hunk, lines: lines.map(\.line)), targetID: hunkCopyID)
            } label: {
                Image(systemName: hunkCopied ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(hunkCopied ? palette.focus.color : palette.foregroundMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(
                hunkCopied
                    ? (GoatL10n.sourceText("Copied", ko: "복사됨", locale: effectiveLocale))
                    : (GoatL10n.sourceText("Copy hunk", ko: "변경 블록 복사", locale: effectiveLocale))
            )

            if let requests = hunkRequests[hunk.id], !requests.isEmpty {
                ReviewHunkActionsMenu(
                    requests: requests,
                    isRunning: runningHunkID == hunk.id,
                    isBlocked: isHunkActionBlocked,
                    locale: effectiveLocale,
                    onChoose: onHunkAction
                )
            }

            if !wrapped {
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.diffHunkSurface.color)
    }

    private func copyDiffText(_ value: String, targetID: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
        GoatHaptics.shared.trigger(.selectionTick)
        copiedTargetID = targetID
        copyResetTask?.cancel()
        copyResetTask = Task {
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            guard !Task.isCancelled else { return }
            if copiedTargetID == targetID {
                copiedTargetID = nil
            }
        }
    }

    private func lineRowView(
        _ line: ReviewRenderableLineRow,
        lineIndex: Int,
        wrapped: Bool,
        fontSize: CGFloat
    ) -> some View {
        let isSelected = selectedLineIDs.contains(line.id)
        return lineContent(line, index: lineIndex, isSelected: isSelected, wrapped: wrapped, fontSize: fontSize)
            .contentShape(Rectangle())
            .onTapGesture { onTapLine(lineIndex) }
            .onLongPressGesture(minimumDuration: 0.35) { onLongPressLine(lineIndex) }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
            .accessibilityHint(
                GoatL10n.sourceText("Tap to comment on this line, or long press to select a range.", ko: "탭하여 이 줄에 댓글을 남기거나 길게 눌러 범위를 선택하세요.", locale: effectiveLocale)
            )
    }

    private func lineContent(
        _ line: ReviewRenderableLineRow,
        index: Int? = nil,
        isSelected: Bool,
        wrapped: Bool,
        fontSize: CGFloat
    ) -> some View {
        HStack(alignment: .top, spacing: 0) {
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

            Text(lineText(line, index: index))
                .font(.system(size: fontSize, weight: .regular, design: .monospaced))
                .lineLimit(wrapped ? nil : 1)
                .fixedSize(horizontal: !wrapped, vertical: true)
                .frame(maxWidth: wrapped ? .infinity : nil, alignment: .leading)
                .padding(.trailing, 12)
                .padding(.vertical, 3)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(rowBackgroundColor(for: line.change, isSelected: isSelected))
    }

    /// Lines shown around a hunk are not part of the file's diff, so they have no index and take no colors from it.
    private func lineText(_ line: ReviewRenderableLineRow, index: Int?) -> AttributedString {
        (index == nil ? ReviewDiffHighlight() : highlight)
            .text(for: line, at: index ?? 0, palette: palette, isDark: colorScheme == .dark)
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
