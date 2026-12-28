import SwiftUI

private let approvalCardRadius: CGFloat = GoatTokens.Radius.pairingCard // 24pt iOS Recessed Precision card rhythm
private let approvalControlRadius: CGFloat = 10

struct ApprovalsSectionCard<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            content()
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: approvalCardRadius, style: .continuous))
    }
}

struct ApprovalsRowDivider: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
    }
}

/// Tactile monochrome outlined control (`PHIL-03`, `PHIL-05`, >= 44pt touch target).
struct ApprovalOutlineButton: View {
    @Environment(\.goatPalette) private var palette

    let label: String
    let isDisabled: Bool
    var a11yLabel: String? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(label)
                .goatScaledFont(size: 13, weight: .semibold)
                .foregroundStyle(isDisabled ? palette.foregroundMuted.color : palette.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .overlay(
                    RoundedRectangle(cornerRadius: approvalControlRadius, style: .continuous)
                        .strokeBorder(
                            isDisabled ? palette.hairlineColor : palette.border.color,
                            lineWidth: GoatTokens.Layout.borderWidth
                        )
                )
                .contentShape(RoundedRectangle(cornerRadius: approvalControlRadius, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .accessibilityLabel(isDisabled ? label : (a11yLabel ?? label))
    }
}

/// Quiet inline status indicator: neutral monochrome by default, dot only on warn/danger (`PHIL-02`, `INV-01`).
struct ApprovalStatusBadge: View {
    @Environment(\.goatPalette) private var palette

    let label: String
    let tone: String

    private var dotColor: Color? {
        switch tone {
        case "danger": palette.danger.color
        case "warn": palette.warning.color
        default: nil
        }
    }

    private var textColor: Color {
        switch tone {
        case "danger": palette.danger.color
        case "warn": palette.warning.color
        default: palette.foregroundMuted.color
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            if let dotColor {
                Circle()
                    .fill(dotColor)
                    .frame(width: 6, height: 6)
                    .accessibilityHidden(true)
            }
            Text(label)
                .goatScaledFont(size: 12, weight: .semibold)
                .foregroundStyle(textColor)
        }
    }
}

/// Host-authored signed facts (`SignedFacts` in `AgentApprovalsSection.tsx`).
struct SignedFactsBlock: View {
    @Environment(\.goatPalette) private var palette

    let fields: [SignedDisplayField]

    var body: some View {
        if !fields.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(field.label)
                            .goatScaledFont(size: 12, weight: .regular)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(field.value)
                            .goatScaledFont(size: 12, weight: .regular)
                            .foregroundStyle(palette.foreground.color)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                }
            }
        }
    }
}

/// Untrusted agent prose kept visually apart from signed facts with a dashed hairline and explicit header.
struct UnverifiedAgentReasonBox: View {
    @Environment(\.goatPalette) private var palette

    let reason: String?
    let label: String

    var body: some View {
        if let words = reason?.trimmingCharacters(in: .whitespacesAndNewlines), !words.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                Text(label)
                    .goatScaledFont(size: 12, weight: .semibold)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(words)
                    .goatScaledFont(size: 12, weight: .regular)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(
                RoundedRectangle(cornerRadius: approvalControlRadius, style: .continuous)
                    .strokeBorder(
                        palette.foregroundMuted.color.opacity(0.55),
                        style: StrokeStyle(lineWidth: GoatTokens.Layout.hairlineWidth, dash: [5, 4])
                    )
            )
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(label). \(words)")
        }
    }
}
