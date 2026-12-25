import SwiftUI

/// Inline diff card an opened `.fileChange` work-log row shows (RN `FileChangeInlineDiff`).
/// Enforces `ThreadInlineFileDiffExtractor.inlineDiffMaxLines` (400 lines) so oversized edits
/// never freeze 120Hz scrolling, offering an "Open full diff" escape hatch and monochrome copy button.
struct ThreadInlineDiffView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadFeedStaticRendering) private var staticRendering

    let unifiedDiff: String
    let displayPath: String?
    let precomputedLineCount: Int?
    let onOpenFullDiff: (() -> Void)?

    @State private var copiedDiff = false
    @State private var copyResetTask: Task<Void, Never>?

    init(
        unifiedDiff: String,
        displayPath: String? = nil,
        precomputedLineCount: Int? = nil,
        onOpenFullDiff: (() -> Void)? = nil
    ) {
        self.unifiedDiff = unifiedDiff
        self.displayPath = displayPath
        self.precomputedLineCount = precomputedLineCount
        self.onOpenFullDiff = onOpenFullDiff
    }

    private var effectiveLineCount: Int {
        precomputedLineCount ?? ThreadInlineFileDiffExtractor.inlineDiffLineCount(for: unifiedDiff)
    }

    private var exceedsInlineLimit: Bool {
        effectiveLineCount > ThreadInlineFileDiffExtractor.inlineDiffMaxLines
    }

    private func localized(_ english: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(english, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if displayPath != nil || onOpenFullDiff != nil {
                headerBar
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }
            if exceedsInlineLimit {
                oversizedNotice
            } else {
                diffBody
            }
        }
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(palette.card.color.opacity(0.35))
        )
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.leading, ThreadWorkLogMetrics.detailIndent)
        .onDisappear { copyResetTask?.cancel() }
    }

    private var headerBar: some View {
        HStack(spacing: 8) {
            if let onOpenFullDiff {
                Button(action: onOpenFullDiff) {
                    HStack(spacing: 6) {
                        Text(displayPath ?? localized("File diff"))
                            .font(ThreadWorkLogMetrics.detailFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Image(systemName: "arrow.up.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                    }
                    .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(displayPath.map { localized("Open full diff for \($0)") } ?? localized("Open full diff"))
            } else if let displayPath {
                Text(displayPath)
                    .font(ThreadWorkLogMetrics.detailFont)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            } else {
                Spacer(minLength: 0)
            }

            Button(action: copyDiff) {
                Image(systemName: copiedDiff ? "checkmark" : "doc.on.doc")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(
                        copiedDiff
                            ? palette.statusOnline.color
                            : ThreadRNFeedStyle.footerIconSubtle(for: palette).color
                    )
                    .frame(width: 32, height: 32)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(copiedDiff ? localized("Copied diff") : localized("Copy diff"))
        }
        .padding(.leading, 10)
        .padding(.trailing, 4)
    }

    private var oversizedNotice: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(localized("\(effectiveLineCount.formatted()) lines is too long to show inline."))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if let onOpenFullDiff {
                Button(action: onOpenFullDiff) {
                    HStack(spacing: 4) {
                        Text(localized("Open full diff"))
                            .font(.caption.weight(.medium))
                        Image(systemName: "arrow.up.right")
                            .font(.caption.weight(.semibold))
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var diffBody: some View {
        let lines = ThreadDiffLineKind.classifyUnifiedDiff(unifiedDiff)
        return ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
            if staticRendering {
                linesStack(lines)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    linesStack(lines).fixedSize(horizontal: true, vertical: true)
                }
            }
        }
        .textSelection(.enabled)
    }

    private func linesStack(_ lines: [(line: String, kind: ThreadDiffLineKind)]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, entry in
                Text(entry.line.isEmpty ? " " : entry.line)
                    .font(ThreadWorkLogMetrics.detailFont)
                    .foregroundStyle(foreground(entry.kind))
                    .lineLimit(1)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(background(entry.kind))
            }
        }
    }

    private func foreground(_ kind: ThreadDiffLineKind) -> Color {
        switch kind {
        case .addition: return palette.diffAddForeground.color
        case .deletion: return palette.diffRemoveForeground.color
        case .hunkHeader: return palette.diffHunkForeground.color
        case .fileHeader: return palette.foregroundMuted.color
        case .context: return palette.foreground.color
        }
    }

    private func background(_ kind: ThreadDiffLineKind) -> Color {
        switch kind {
        case .addition: return palette.diffAddSurface.color
        case .deletion: return palette.diffRemoveSurface.color
        case .hunkHeader: return palette.diffHunkSurface.color
        case .fileHeader, .context: return .clear
        }
    }

    private func copyDiff() {
        ThreadFeedClipboard.copy(unifiedDiff)
        haptics?.selectionTick()
        copiedDiff = true
        copyResetTask?.cancel()
        copyResetTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(1_200))
            guard !Task.isCancelled else { return }
            copiedDiff = false
        }
    }
}

/// Quiet inline loading state shown while `get_turn_item` fetches a withheld `file_change` patch.
struct ThreadInlineDiffLoadingView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    private func localized(_ english: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(english, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    var body: some View {
        HStack(spacing: 8) {
            ProgressView()
                .controlSize(.small)
            Text(localized("Loading diff…"))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(.leading, ThreadWorkLogMetrics.detailIndent)
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(localized("Loading diff"))
    }
}

/// Concise fallback note shown when a `file_change` diff is unavailable, empty, or failed to load.
struct ThreadInlineDiffNoteView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let message: String
    let onRetry: (() -> Void)?
    let onOpenFullDiff: (() -> Void)?

    private func localized(_ english: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(english, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(ThreadWorkLogL10n.detailState(message, GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            if onRetry != nil || onOpenFullDiff != nil {
                HStack(spacing: 14) {
                    if let onRetry {
                        Button(localized("Retry"), action: onRetry)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .buttonStyle(.plain)
                    }
                    if let onOpenFullDiff {
                        Button(action: onOpenFullDiff) {
                            HStack(spacing: 4) {
                                Text(localized("Open full diff"))
                                    .font(.caption.weight(.medium))
                                Image(systemName: "arrow.up.right")
                                    .font(.caption.weight(.semibold))
                            }
                            .foregroundStyle(palette.foreground.color)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(.leading, ThreadWorkLogMetrics.detailIndent)
        .padding(.vertical, 4)
    }
}
