import SwiftUI

/// RN `GoatBotStepsMark` (`GoatBotStepsMark.tsx`):
/// 14pt horizontal inset caption button above a bot reply (or trailing at the bottom while live).
/// Collapsed by default; tapping toggles an indented left-bordered vertical list of real steps
/// with `· running` / `· failed` suffixes and `"Earlier work, not listed"`, or renders a quiet
/// non-tappable caption when `steps.isEmpty` or `kind == .elsewhere`.
struct GoatBotStepsMarkView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let mark: GoatBotActivityMark
    let isOpen: Bool
    let onToggle: (String) -> Void
    var onWillToggleDisclosure: (() -> Void)? = nil

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        switch mark {
        case .elsewhere(let host):
            Text(GoatBotActivityStepSummary.elsewhereCaption(host: host, locale: effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 14)
                .padding(.vertical, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
        case .steps(let line):
            stepsContent(line)
        }
    }

    @ViewBuilder
    private func stepsContent(_ line: GoatBotActivityLine) -> some View {
        let expandable = !line.steps.isEmpty
        VStack(alignment: .leading, spacing: 4) {
            if expandable {
                Button {
                    onWillToggleDisclosure?()
                    // Perform the disclosure layout change in a single non-animated pass inside LazyVStack
                    // so collapsing tall step stretches never triggers iOS 18/26 blank-viewport culling.
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) {
                        onToggle(line.key)
                    }
                } label: {
                    summaryHeader(line, expandable: true)
                        .frame(minHeight: 32, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(headerSummaryText(line))
                .accessibilityValue(isOpen ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
                .accessibilityHint(isOpen ? BotL10n.chatStepsCollapseHint(effectiveLocale) : BotL10n.chatStepsExpandHint(effectiveLocale))
            } else {
                summaryHeader(line, expandable: false)
                    .padding(.vertical, 4)
            }

            if expandable && isOpen {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(line.steps) { step in
                        stepRow(step)
                    }
                    if line.earlier {
                        Text(GoatBotActivityStepSummary.earlierWorkFootnote(locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(.leading, 10)
                .overlay(alignment: .leading) {
                    Rectangle()
                        .fill(palette.border.color)
                        .frame(width: 1.5)
                        .accessibilityHidden(true)
                }
                .padding(.leading, 4)
                .padding(.top, 2)
                .padding(.bottom, 4)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 2)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func summaryHeader(_ line: GoatBotActivityLine, expandable: Bool) -> some View {
        HStack(spacing: 5) {
            Text(headerSummaryText(line))
                .font(.caption.weight(.medium))
                .foregroundStyle(line.failedCount > 0 ? palette.danger.color : palette.foregroundMuted.color)
                .lineLimit(1)
            if expandable {
                Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
    }

    private func headerSummaryText(_ line: GoatBotActivityLine) -> String {
        var text = line.summary.isEmpty ? BotL10n.chatStepsEarlierWork(effectiveLocale) : line.summary
        if line.live {
            text += " · " + BotL10n.chatStepRunningState(effectiveLocale)
        } else if line.failedCount > 0 {
            text += " · " + BotL10n.chatStepsFailedCount(line.failedCount, effectiveLocale)
        }
        return text
    }

    private func stepRow(_ step: GoatBotActivityStep) -> some View {
        let suffix: String = switch step.state {
        case .running: " · " + BotL10n.chatStepRunningState(effectiveLocale)
        case .failed: " · " + BotL10n.chatStepFailedState(effectiveLocale)
        case .done: ""
        }
        return Text(step.label + suffix)
            .font(.caption)
            .foregroundStyle(step.state == .failed ? palette.danger.color : palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// Pure collapse rules matching RN `GoatBotCollapsibleBubble.tsx:7-24`:
/// long non-streaming bot prose (> 500 chars or > 12 lines, without live visuals or inline media)
/// folds cleanly in-place to 240pt with a fade and a `"Show more"` / `"Show less"` toggle.
public enum GoatBotBubbleCollapseRules {
    public static let maxChars = 500
    public static let maxLines = 12
    public static let maxCollapsedHeight: CGFloat = 240

    public static func shouldCollapse(text: String, isStreaming: Bool, hasVisualCard: Bool = false) -> Bool {
        guard !isStreaming, !hasVisualCard else { return false }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.contains("!["), !trimmed.contains("```live-html"), !trimmed.contains("```chart-json") else {
            return false
        }
        let lineCount = trimmed.split(separator: "\n", omittingEmptySubsequences: false).count
        return trimmed.count > maxChars || lineCount > maxLines
    }
}

/// Collapsible wrapper for long finished bot bubbles (`GoatBotCollapsibleBubble.tsx`).
struct GoatBotCollapsibleBubbleContainer<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatBotHeadlessRender) private var headless
    let rowID: String
    let text: String
    let isStreaming: Bool
    let surfaceFill: Color
    /// Told before the reply opens (true) or folds.
    var onWillToggleDisclosure: ((Bool) -> Void)? = nil
    @ViewBuilder let content: () -> Content
    @State private var expandedRowID: String?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var collapsible: Bool {
        !headless && GoatBotBubbleCollapseRules.shouldCollapse(text: text, isStreaming: isStreaming)
    }

    private var isExpanded: Bool { expandedRowID == rowID }

    var body: some View {
        let collapsed = collapsible && !isExpanded
        VStack(alignment: .leading, spacing: 4) {
            content()
                .frame(maxHeight: collapsed ? GoatBotBubbleCollapseRules.maxCollapsedHeight : nil, alignment: .top)
                .clipped()
                .overlay(alignment: .bottom) {
                    if collapsed {
                        LinearGradient(
                            colors: [surfaceFill.opacity(0), surfaceFill],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                        .frame(height: 40)
                        .allowsHitTesting(false)
                    }
                }
            if collapsible {
                Button {
                    onWillToggleDisclosure?(!isExpanded)
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) {
                        expandedRowID = isExpanded ? nil : rowID
                    }
                } label: {
                    Text(isExpanded
                        ? GoatBotHomeL10n.showLess(locale: effectiveLocale)
                        : GoatBotHomeL10n.showMore(locale: effectiveLocale))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(isExpanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
            }
        }
    }
}
