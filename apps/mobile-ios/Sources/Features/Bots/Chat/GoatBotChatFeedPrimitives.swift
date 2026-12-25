import SwiftUI

/// Feed day-stamp, time caption, and artifact chip primitives extracted from
/// `GoatBotChatFeedViews.swift` so every Chat source stays under the 600-line design-gate cap.
struct GoatBotDayStampView: View {
    @Environment(\.goatPalette) private var palette
    let date: Date
    let now: Date
    let clock: GoatBotClock

    var body: some View {
        let lead = clock.dayLabel(date, now: now)
        HStack(spacing: 12) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            (Text(lead).fontWeight(.semibold) + Text(lead.isEmpty ? "" : " ") + Text(clock.time(date)))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: true, vertical: false)
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 16)
    }
}

/// Clock time under the last message of a bot group; spoken as "Sent at {time}" (GoatBotMessageParts.tsx:208-224).
struct GoatBotTimeCaption: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let date: Date
    let clock: GoatBotClock

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let formatted = clock.time(date)
        Text(formatted)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .accessibilityLabel(BotL10n.sentAt(formatted, copyLocale))
    }
}

/// RN TurnArtifactChip: the artifact's title in a hairline card; tap opens the viewer at that version.
struct GoatBotArtifactRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let artifact: GoatBotArtifactRef
    let onOpen: () -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        Button(action: onOpen) {
            Text(artifact.title)
                .font(.callout)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .accessibilityLabel(BotL10n.openItem(artifact.title, copyLocale))
    }
}

/// All rows of a chat, for a picture of it.
struct GoatBotChatFeedContent: View {
    let viewModel: GoatBotFullViewModel
    let width: CGFloat

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            GoatBotChatFeedRows(viewModel: viewModel, items: viewModel.chatListItems[...], width: width)
        }
        .padding(.horizontal, GoatBotFullMetrics.feedGutter)
    }
}

/// What the rows of a chat show of the time: the day their stamps are named after, and the proposals that ran out.
struct GoatBotFeedMoment: Equatable {
    let today: Date
    let expiredProposalIDs: [String]

    init(_ items: ArraySlice<GoatBotChatListItem>, now: Date, calendar: Calendar) {
        today = calendar.startOfDay(for: now)
        expiredProposalIDs = items.compactMap { item in
            guard case .row(let row, _) = item, case .proposal(let proposal) = row.kind, proposal.isExpired(at: now) else { return nil }
            return proposal.proposalID
        }
    }

    private init(today: Date, expiredProposalIDs: [String]) { (self.today, self.expiredProposalIDs) = (today, expiredProposalIDs) }

    /// What one row shows of it.
    func part(for item: GoatBotChatListItem) -> Self {
        guard !expiredProposalIDs.isEmpty, case .row(let row, _) = item, case .proposal(let proposal) = row.kind else {
            return Self(today: today, expiredProposalIDs: [])
        }
        return Self(today: today, expiredProposalIDs: expiredProposalIDs.filter { $0 == proposal.proposalID })
    }
}

extension GoatBotFullViewModel {
    func isDetailOpen(_ id: String) -> Binding<Bool> {
        Binding { self.openedDetailIDs.contains(id) } set: { isOpen in
            if isOpen { self.openedDetailIDs.insert(id) } else { self.openedDetailIDs.remove(id) }
        }
    }
}
