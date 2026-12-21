import SwiftUI

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Tap and long-press with a pressed tint, as RN `WorkLogPressable` (`features/threads/work-log-layout.tsx:39-69`).
struct ThreadWorkLogPressable: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let onTap: (() -> Void)?
    let onLongPress: () -> Void
    @State private var isPressed = false

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, 2)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(isPressed ? palette.rowSelected.color : Color.clear)
            )
            .contentShape(Rectangle())
            .onTapGesture { onTap?() }
            .onLongPressGesture(minimumDuration: 0.45) {
                onLongPress()
            } onPressingChanged: { pressing in
                isPressed = pressing
            }
    }
}

enum ThreadFeedClipboard {
    static func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// "+6 −2" in diff ink (RN `PullRequestDiffStats` compact).
struct ThreadLineCountsView: View {
    @Environment(\.goatPalette) private var palette
    let counts: ThreadFeedLineCounts

    var body: some View {
        HStack(spacing: 4) {
            Text("+\(counts.additions)").foregroundStyle(palette.diffAddForeground.color)
            Text("\u{2212}\(counts.deletions)").foregroundStyle(palette.diffRemoveForeground.color)
        }
        .font(.caption.weight(.medium))
        .monospacedDigit()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(counts.additions) lines added, \(counts.deletions) removed")
    }
}

/// One work item (RN `ThreadWorkLogRow`, `features/threads/thread-work-log.tsx:995-1570`).
public struct ThreadWorkActivityRowView: View {
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    public let row: ThreadWorkActivityRow
    public let isExpanded: Bool
    public let isCopied: Bool
    public let onToggle: () -> Void
    public let onCopied: () -> Void
    /// Opens a child agent's thread; nil when no thread screen can open, and the row is then a plain work row.
    public let onOpenThread: ((String) -> Void)?

    public init(
        row: ThreadWorkActivityRow,
        isExpanded: Bool,
        isCopied: Bool,
        onToggle: @escaping () -> Void,
        onCopied: @escaping () -> Void,
        onOpenThread: ((String) -> Void)?
    ) {
        self.row = row
        self.isExpanded = isExpanded
        self.isCopied = isCopied
        self.onToggle = onToggle
        self.onCopied = onCopied
        self.onOpenThread = onOpenThread
    }

    private var activity: ThreadFeedActivity { row.activity }
    /// The child thread this row opens, when a thread screen can open it.
    /// Kept strictly on non-expandable notification / mid-turn `thread_created` rows so expandable
    /// `dynamic_tool` calls (`task.create`, `thread.launch`, `thread.send`) keep their disclosure toggle.
    private var openableChild: String? {
        guard onOpenThread != nil, let notified = activity.notifiedChildThreadID else { return nil }
        if activity.kind == .threadCreated, let scoped = activity.turnThreadCards.first?.resolvedOpenThreadID {
            return scoped
        }
        return notified
    }
    /// Inline kind badge shown on `thread_created` / `task.create` / `thread.launch` activity rows.
    private var inlineChildBadgeKind: ThreadChildKind? {
        if let card = activity.turnThreadCards.first { return card.childKind }
        if activity.kind == .threadCreated { return .subthread }
        return nil
    }
    private var iconColor: Color { ThreadRNFeedStyle.footerIconSubtle(for: palette).color }

    public var body: some View {
        if activity.isSevereProviderError {
            errorRow
        } else {
            VStack(alignment: .leading, spacing: 0) {
                header
                if isExpanded, activity.canExpand {
                    details
                        .transition(.opacity)
                }
            }
        }
    }

    private var label: String {
        if isExpanded, activity.kind == .reasoning {
            return activity.lifecycle == .inProgress ? "Thinking" : "Thought"
        }
        return row.standInLabel ?? activity.displayLabel
    }

    private var header: some View {
        HStack(spacing: ThreadWorkLogMetrics.iconGap) {
            if row.isLive && !isExpanded {
                ThreadShimmerLabel(label, glyph: activity.rowGlyph)
            } else {
                ThreadWorkLogGlyphView(activity.rowGlyph, color: glyphColor)
                    .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
                labelText
            }
            HStack(spacing: 4) {
                if let inlineKind = inlineChildBadgeKind {
                    ThreadChildKindBadge(kind: inlineKind)
                        .padding(.trailing, 2)
                }
                if isCopied {
                    Text("Copied")
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.statusOnline.color)
                        .padding(.trailing, 4)
                }
                if let counts = activity.lineCounts {
                    ThreadLineCountsView(counts: counts).padding(.trailing, 4)
                }
                Group {
                    if activity.canExpand {
                        ThreadDisclosureChevronView(isExpanded: isExpanded, direction: .down, size: 11, color: iconColor)
                    } else if openableChild != nil {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(iconColor)
                    } else {
                        Color.clear
                    }
                }
                .frame(width: 16, height: 16)
            }
            .fixedSize()
        }
        .frame(minHeight: ThreadWorkLogMetrics.rowMinHeight)
        .modifier(ThreadWorkLogPressable(onTap: tap, onLongPress: copy))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityHint(accessibilityHint)
        .accessibilityAddTraits(activity.canExpand || openableChild != nil ? .isButton : [])
        .accessibilityAction(named: "Copy") { copy() }
    }

    private var labelText: some View {
        var text = Text(label)
        if let answer = activity.questionAnswer {
            text = text + Text("  \(answer)").foregroundStyle(isExpanded ? tertiaryInk : palette.foreground.color)
        }
        return text
            .font(ThreadWorkLogMetrics.labelFont)
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
            .truncationMode(.tail)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var tertiaryInk: Color { ThreadRNFeedStyle.footerSecondaryInk(for: palette).color }

    /// A failed call draws its glyph at 40% danger (`thread-work-log.tsx:1340-1348`).
    private var glyphColor: Color {
        if activity.isUsageLimit { return palette.warning.color }
        if activity.kind == .systemNotice { return palette.danger.color }
        if activity.outcome == .failure { return palette.danger.color.opacity(0.4) }
        return iconColor
    }

    private var accessibilityLabel: String {
        var value = label
        if let answer = activity.questionAnswer { value += ": \(answer)" }
        if let counts = activity.lineCounts {
            value += ", \(counts.additions) \(counts.additions == 1 ? "line" : "lines") added, \(counts.deletions) removed"
        }
        if activity.outcome == .failure { value += ", tool call failed" }
        return value
    }

    private var accessibilityHint: String {
        if openableChild != nil {
            if inlineChildBadgeKind == .subthread {
                return "Opens this subthread. Long press to copy."
            }
            return "Opens this agent's thread. Long press to copy."
        }
        if activity.canExpand { return "Double tap to \(isExpanded ? "hide" : "show") full details. Long press to copy." }
        return "Long press to copy."
    }

    private func tap() {
        if let child = openableChild, let onOpenThread {
            onOpenThread(child)
            return
        }
        guard activity.canExpand else { return }
        haptics?.selectionTick()
        withAnimation(ThreadWorkLogMetrics.disclosureAnimation) { onToggle() }
    }

    private func copy() {
        ThreadFeedClipboard.copy(activity.copyText)
        haptics?.selectionTick()
        onCopied()
    }

    @ViewBuilder
    private var details: some View {
        let isReasoning = activity.kind == .reasoning
        VStack(alignment: .leading, spacing: 6) {
            if let answer = activity.questionAnswer {
                Text(answer)
                    .font(ThreadWorkLogMetrics.labelFont)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            if activity.kind == .fileChange, activity.lifecycle != .failed, let diff = activity.inlineDiff {
                ThreadInlineDiffView(unifiedDiff: diff)
            }
            if !(activity.kind == .fileChange && activity.inlineDiff != nil && activity.lifecycle != .failed) {
                ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
                    VStack(alignment: .leading, spacing: 6) {
                        if let call = activity.callText, !isReasoning {
                            Text(call)
                                .font(ThreadWorkLogMetrics.detailFont)
                                .foregroundStyle(palette.foreground.color)
                                .textSelection(.enabled)
                        }
                        if let detail = activity.detail {
                            if isReasoning {
                                // RN useThreadFeedMarkdown.tsx:465-474 uses assistant Markdown for reasoning.
                                ThreadMarkdownRendererView(
                                    blocks: MarkdownBlockParser.parseCached(detail),
                                    isMutedProse: true,
                                    trailingFenceOpen: (activity.isStreaming || activity.lifecycle == .inProgress)
                                        && ThreadRichFenceRoute.endsInsideOpenFence(detail)
                                )
                                .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                            } else {
                                Text(detail)
                                    .font(ThreadWorkLogMetrics.detailFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .textSelection(.enabled)
                            }
                        }
                        if let exitCode = activity.exitCode, exitCode != 0 {
                            Text("exit \(exitCode)")
                                .font(ThreadWorkLogMetrics.detailFont)
                                .foregroundStyle(palette.danger.color)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.trailing, 8)
                }
            }
        }
        .padding(.leading, isReasoning ? ThreadWorkLogMetrics.detailIndent : 0)
        .padding(.top, 2)
        .padding(.bottom, 4)
    }

    /// A failed provider error (`thread-work-log.tsx:1022-1109`): never expands, long-press copies.
    private var errorRow: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: ThreadWorkLogMetrics.iconGap) {
                ThreadWorkLogGlyphView(.symbol("exclamationmark.circle"), color: activity.isUsageLimit ? palette.warning.color : palette.danger.color)
                    .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
                Text(activity.displayLabel)
                    .font(ThreadWorkLogMetrics.labelFont.weight(.medium))
                    .foregroundStyle(activity.isUsageLimit ? palette.warning.color : palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if isCopied {
                    Text("Copied")
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.statusOnline.color)
                }
                Text(activity.createdAt, format: .dateTime.month(.abbreviated).day().hour().minute())
                    .font(.caption)
                    .foregroundStyle(tertiaryInk)
            }
            if !activity.isUsageLimit, let message = activity.detail {
                Text(message)
                    .font(ThreadWorkLogMetrics.labelFont)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            }
            if let log = activity.callText {
                Text(log)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .padding(.leading, ThreadWorkLogMetrics.detailIndent)
                    .padding(.top, 4)
            }
        }
        .padding(.vertical, 4)
        .modifier(ThreadWorkLogPressable(onTap: nil, onLongPress: copy))
        .accessibilityElement(children: .combine)
        .accessibilityHint("Long press to copy.")
        .accessibilityAction(named: "Copy") { copy() }
    }
}

/// Inline diff an opened file edit shows (RN `FileChangeInlineDiff`).
struct ThreadInlineDiffView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let unifiedDiff: String

    var body: some View {
        let lines = ThreadDiffLineKind.classifyUnifiedDiff(unifiedDiff)
        ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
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
}

