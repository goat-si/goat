import SwiftUI

/// RN MobileProactiveBriefingCard (MobileProactiveBriefingCard.tsx:256-475): the main bot's unread briefing above the feed.
struct GoatBotBriefingCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let briefing: GoatBotBriefing
    let viewModel: GoatBotFullViewModel

    private var visibleItems: [GoatBotBriefingItem] {
        viewModel.briefingShowsAllItems ? briefing.items : Array(briefing.items.prefix(GoatBotBriefing.collapsedItemCount))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Circle()
                    .fill(palette.foreground.color)
                    .frame(width: 8, height: 8)
                Text(briefing.kind.label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Button("Dismiss") { Task { await viewModel.dismissBriefing() } }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .buttonStyle(.plain)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .disabled(viewModel.briefingBusy)
                    .accessibilityLabel("Dismiss briefing")
            }
            Text(briefing.title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            if !briefing.summary.trimmingCharacters(in: .whitespaces).isEmpty {
                Text(briefing.summary)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(visibleItems) { item in
                itemView(item)
            }
            let hidden = briefing.items.count - visibleItems.count
            if hidden > 0 {
                Button("Show \(hidden) more") { viewModel.briefingShowsAllItems = true }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            if let error = viewModel.briefingError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }
        }
        .padding(GoatBotFullMetrics.briefingPadding)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.briefingRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.briefingRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .task(id: briefing.id) { await viewModel.loadBriefingDrafts() }
    }

    private func itemView(_ item: GoatBotBriefingItem) -> some View {
        let whyOpen = viewModel.expandedWhyKeys.contains(item.causeKey)
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(item.sourceLabel)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 8)
                Button("Why this fired") { viewModel.toggleWhy(item.causeKey) }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .buttonStyle(.plain)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .accessibilityValue(whyOpen ? "Expanded" : "Collapsed")
            }
            Text(item.title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            if !item.summary.trimmingCharacters(in: .whitespaces).isEmpty {
                Text(item.summary)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if whyOpen { whyView(item) }
            GoatBotWrapLayout(spacing: 8) {
                if item.threadID != nil {
                    actionButton("Open thread") { viewModel.openBriefingThread(item) }
                }
                if item.externalURL != nil {
                    actionButton("Open PR") { viewModel.openBriefingPR(item) }
                }
                if viewModel.parity.drafts[item.causeKey]?.canReply == true {
                    actionButton(GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)).draftReply) {
                        Task { await viewModel.openDraftReply(item) }
                    }
                }
                actionButton("Snooze") { viewModel.toggleSnooze(item.causeKey) }
                actionButton("Mute") { Task { await viewModel.mute(item) } }
            }
            if viewModel.snoozeOpenKey == item.causeKey {
                HStack(spacing: 8) {
                    ForEach(GoatBotSnoozeDuration.allCases, id: \.self) { duration in
                        actionButton(duration.label) { Task { await viewModel.snooze(item, for: duration) } }
                    }
                }
            }
        }
        .padding(12)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.briefingItemRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.briefingItemRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private func whyView(_ item: GoatBotBriefingItem) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(item.whySurfaced)
                .font(.caption)
                .foregroundStyle(palette.foreground.color)
            Text("Trigger: \(briefing.trigger.label)")
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if !briefing.sourcesScanned.isEmpty {
                Text("Sources: \(briefing.sourcesScanned.joined(separator: ", "))")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if !briefing.incompleteSources.isEmpty {
                Text("Incomplete: \(briefing.incompleteSources.joined(separator: ", "))")
                    .font(.caption)
                    .foregroundStyle(palette.warning.color)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private func actionButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action)
            .font(.caption.weight(.medium))
            .foregroundStyle(palette.foreground.color)
            .buttonStyle(.plain)
            .padding(.horizontal, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .disabled(viewModel.briefingBusy)
    }
}

/// Presents the open draft reply. The chat holds it, so a briefing that refreshes away never takes the edited text along.
struct GoatBotDraftReplyPresentation: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel

    func body(content: Content) -> some View {
        content.sheet(item: Binding(get: { viewModel.parity.draftReply }, set: { if $0 == nil { viewModel.closeDraftReply() } })) { reply in
            GoatBotDraftReplySheet(viewModel: viewModel, reply: viewModel.parity.draftReply ?? reply)
                .environment(\.goatPalette, palette)
        }
    }
}
