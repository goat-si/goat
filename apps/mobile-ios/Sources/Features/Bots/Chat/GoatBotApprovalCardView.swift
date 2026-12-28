import SwiftUI

/// RN ChildApproval + PendingApprovalCard (threads/ChildThreadApprovals.tsx:36-99, threads/PendingApprovalCard.tsx:150-305):
/// heading, warning badge, title, request text, reason, full-access explanation, actions and the closed notice.
public struct GoatBotApprovalCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var explanationOpen = false

    let approval: GoatBotApproval
    let isResponding: Bool
    let isClosed: Bool
    let error: String?
    let onRespond: (GoatBotApprovalDecision) -> Void

    public init(
        approval: GoatBotApproval,
        isResponding: Bool,
        isClosed: Bool,
        error: String?,
        onRespond: @escaping (GoatBotApprovalDecision) -> Void
    ) {
        self.approval = approval
        self.isResponding = isResponding
        self.isClosed = isClosed
        self.error = error
        self.onRespond = onRespond
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var presentation: GoatBotApprovalPresentation { goatBotApprovalPresentation(approval, locale: effectiveLocale) }
    private var isLive: Bool { approval.responseCapability == .live }
    private var buttonsDisabled: Bool { !isLive || isResponding || isClosed || !approval.canOperate }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(approval.localizedHeading(locale: effectiveLocale))
                .font(.subheadline.weight(.bold))
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
            card
            if let error {
                Text(error)
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .accessibilityAddTraits(.updatesFrequently)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 6) {
                    Image(systemName: presentation.symbolName)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.warning.color)
                    Text(presentation.badge)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.warning.color)
                        .accessibilityAddTraits(.isHeader)
                }
                Text(presentation.title)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            request
            actions
        }
        .padding(GoatBotFullMetrics.approvalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    @ViewBuilder
    private var request: some View {
        if let humanApproval = approval.humanApproval {
            HumanApprovalCardSection(card: humanApproval)
            if humanApproval.actionSummary.isEmpty,
               let fallbackDetail = approval.detail.flatMap(AgentApprovalsCore.sanitizeUnverifiedReason) {
                UnverifiedAgentReasonBox(
                    reason: fallbackDetail,
                    label: AgentApprovalsText(locale: effectiveLocale).unverified
                )
            }
        } else {
            if let detail = approval.detail {
                let text = GoatBotApprovalText(detail)
                Text(text.head)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                if let note = text.localizedHiddenNote(locale: effectiveLocale) {
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(palette.warning.color)
                    Text(text.tail)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
            }
            if let reason = approval.reason {
                Text(reason)
                    .font(.caption)
                    .foregroundStyle(palette.warning.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        if let override = approval.fullAccessOverride {
            Button {
                explanationOpen.toggle()
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(BotL10n.chatWhyAsked(effectiveLocale))
                        .font(.caption.weight(.bold))
                        .underline()
                        .foregroundStyle(palette.foregroundMuted.color)
                    if explanationOpen {
                        Text(override.localizedExplanation(locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.leading)
                    }
                }
            }
            .buttonStyle(.plain)
            .accessibilityValue(explanationOpen ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
        }
        if !isLive {
            Text(BotL10n.notResumable(effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        if let warning = presentation.warning {
            Text(warning)
                .font(.caption)
                .foregroundStyle(palette.warning.color)
        }
    }

    @ViewBuilder
    private var actions: some View {
        if isClosed {
            VStack(alignment: .leading, spacing: 4) {
                Text(BotL10n.requestClosedTitle(effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(BotL10n.requestClosedDetail(effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        } else if approval.isCut {
            Text(GoatBotParityCopy(effectiveLocale).cutRequest)
                .font(.subheadline)
                .foregroundStyle(palette.warning.color)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            VStack(alignment: .leading, spacing: 12) {
                GoatBotWrapLayout(spacing: 8) {
                    ForEach(presentation.options, id: \.self) { option in
                        GoatBotPillButton(
                            label: option.label,
                            isPrimary: option.isPrimary,
                            isDisabled: buttonsDisabled
                        ) {
                            onRespond(option.decision)
                        }
                    }
                }
                if isResponding {
                    Text(BotL10n.chatApprovalWaiting(effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if !approval.canOperate {
                    Text(BotL10n.chatApprovalCannotRespond(effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }
}

/// Flow layout for a row of buttons that wraps like RN flex-row flex-wrap.
struct GoatBotWrapLayout: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .greatestFiniteMagnitude
        var x: CGFloat = 0
        var y: CGFloat = 0
        var lineHeight: CGFloat = 0
        var widest: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                y += lineHeight + spacing
                x = 0
                lineHeight = 0
            }
            x += size.width + spacing
            widest = max(widest, x - spacing)
            lineHeight = max(lineHeight, size.height)
        }
        return CGSize(width: min(widest, width), height: y + lineHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var lineHeight: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > bounds.minX && x + size.width > bounds.maxX {
                y += lineHeight + spacing
                x = bounds.minX
                lineHeight = 0
            }
            subview.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
            x += size.width + spacing
            lineHeight = max(lineHeight, size.height)
        }
    }
}

