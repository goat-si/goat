import SwiftUI

/// Structured `human_approval/1` signed display section shared across Inbox and Bot approval cards.
/// Keeps signed host facts (action summary, target host/scope, risk tier, lease TTL, safe origin)
/// visually separated from any `unverifiedAgentReason` prose, never exposing raw secrets/tokens.
struct HumanApprovalCardSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let card: HumanApprovalCardView

    private var text: AgentApprovalsText {
        AgentApprovalsText(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private var allSignedFacts: [SignedDisplayField] {
        var rows: [SignedDisplayField] = []
        if let host = card.targetHost, !host.isEmpty {
            rows.append(SignedDisplayField(label: text.targetLabel, value: host))
        }
        if let scope = card.scope, !scope.isEmpty {
            rows.append(SignedDisplayField(label: text.scopeLabel, value: scope))
        }
        if let origin = card.safeOrigin, !origin.isEmpty {
            rows.append(SignedDisplayField(label: text.originLabel, value: origin))
        }
        rows.append(contentsOf: card.signedDisplayFields)
        return rows
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if card.riskClass != nil || card.leaseTtlLabel != nil {
                HStack(spacing: 12) {
                    if let risk = card.riskClass {
                        ApprovalStatusBadge(label: text.riskLabel(risk), tone: card.riskTone ?? risk.tone)
                    }
                    if let ttl = card.leaseTtlLabel, !ttl.isEmpty {
                        Text("\(text.leaseDurationLabel): \(text.leaseDurationValue(ttl))")
                            .goatScaledFont(size: 12, weight: .medium)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
            if !card.actionSummary.isEmpty {
                Text(card.actionSummary)
                    .goatScaledFont(size: 14, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            SignedFactsBlock(fields: allSignedFacts)
            UnverifiedAgentReasonBox(reason: card.unverifiedAgentReason, label: text.unverified)
        }
    }
}
