import SwiftUI

/// RN `GoatBotTaskSummary` (`GoatBotTaskRow.tsx:147-196`):
/// collapses long summaries (> 160 chars or > 4 lines) to 4 lines by default with a localized
/// `"Show more"` / `"Show less"` toggle, keyed by `workKey` so row reuse never leaks expanded state.
struct GoatBotTaskSummaryView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let workKey: String
    let summary: String

    @State private var expandedWorkKey: String?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isLong: Bool { GoatBotTaskSummaryFold.isLong(summary) }
    private var isExpanded: Bool { expandedWorkKey == workKey }

    /// The bot writes Markdown. Its links open through the sheet's own link handler, as they do in the chat.
    static func words(_ summary: String, palette: GoatColorPalette) -> AttributedString {
        ThreadInlineMarkdownRenderer.attributedString(
            for: GoatBotThreadLinks.native(summary, namingMachine: true), palette: palette, baseFont: .subheadline, baseColor: palette.foreground.color, canOpenFeedFile: false
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(Self.words(summary, palette: palette))
                .tint(palette.foreground.color)
                .lineLimit((isLong && !isExpanded) ? GoatBotTaskSummaryFold.maxCollapsedLines : nil)
                .fixedSize(horizontal: false, vertical: true)
            if isLong {
                Button {
                    withAnimation(.snappy(duration: 0.18)) {
                        expandedWorkKey = isExpanded ? nil : workKey
                    }
                } label: {
                    Text(isExpanded
                        ? GoatBotHomeL10n.showLess(locale: effectiveLocale)
                        : GoatBotHomeL10n.showMore(locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: 36, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(isExpanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Expandable inline work details rendered beneath a Bot Home work row when the user toggles
/// `"Show work"` / `"Hide work"` (`MobileBotTaskList.tsx:146,225`, `mobileBotWorkDetails.tsx:212-265`).
struct GoatBotHomeWorkDetailsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let item: GoatBotHomeWorkItem
    let isActivityExpanded: Bool
    let onToggleActivity: () -> Void
    let onOpenThread: (ThreadSummary) -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        let trimmedSummary = item.summary.trimmingCharacters(in: .whitespacesAndNewlines)
        VStack(alignment: .leading, spacing: 8) {
            if !trimmedSummary.isEmpty {
                GoatBotTaskSummaryView(workKey: item.id, summary: trimmedSummary)
            }

            if !item.childThreads.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(item.childThreads) { child in
                        Button {
                            onOpenThread(child)
                        } label: {
                            HStack(spacing: 8) {
                                Circle()
                                    .fill(child.status == .working || child.runState == .running
                                        ? palette.foreground.color : palette.iconMuted.color)
                                    .frame(width: 6, height: 6)
                                    .accessibilityHidden(true)
                                Text(BotL10n.threadTitle(child.title, effectiveLocale))
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Spacer(minLength: 4)
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityHidden(true)
                            }
                            .frame(minHeight: 36)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }

            if !item.activityEntries.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Button(action: onToggleActivity) {
                        HStack(spacing: 6) {
                            Text(GoatBotHomeL10n.activityTitle(locale: effectiveLocale))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                            Image(systemName: isActivityExpanded ? "chevron.down" : "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                            Spacer(minLength: 0)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(isActivityExpanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))

                    if isActivityExpanded {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(item.activityEntries) { entry in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(entry.text)
                                        .font(.caption)
                                        .foregroundStyle(palette.foreground.color)
                                        .fixedSize(horizontal: false, vertical: true)
                                    Text(entry.actorLabel)
                                        .font(.caption2)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                        }
                        .padding(.leading, 8)
                    }
                }
            } else if item.childThreads.isEmpty && trimmedSummary.isEmpty {
                Text(GoatBotHomeL10n.noOtherWork(locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.leading, 14)
        .padding(.vertical, 6)
        .overlay(alignment: .leading) {
            Rectangle()
                .fill(palette.border.color)
                .frame(width: 1.5)
                .accessibilityHidden(true)
        }
        .padding(.leading, 4)
        .padding(.bottom, 6)
    }
}
