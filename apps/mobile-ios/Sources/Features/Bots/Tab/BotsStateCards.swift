import SwiftUI

/// Pair card, connection strip and pending skeleton from BotsTabScreen.tsx and BotsRosterPending.tsx.
struct BotsPairCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    /// Nil while Add Environment has no registered screen: the button is hidden, never pointed elsewhere.
    let onScan: (() -> Void)?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "qrcode.viewfinder")
                    .font(.system(size: 18))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 36, height: 36)
                    .background(palette.groupedCard.color, in: Circle())
                VStack(alignment: .leading, spacing: 2) {
                    Text(DemoModeText.pairTitle.string(effectiveLocale))
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(DemoModeText.whatGoatDoes.string(effectiveLocale))
                        .font(.system(size: 12))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .padding(.bottom, 12)
            Text(BotL10n.pairInstructions(effectiveLocale))
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.bottom, onScan == nil ? 0 : 16)
            if let onScan {
            Button(action: onScan) {
                HStack(spacing: 8) {
                    Image(systemName: "qrcode.viewfinder")
                        .font(.system(size: 16))
                    Text(GoatL10n.string(.adaptiveScanQrCode, locale: effectiveLocale))
                        .font(.system(size: 15, weight: .semibold))
                }
                .foregroundStyle(palette.primaryForeground.color)
                .frame(maxWidth: .infinity, minHeight: 44)
                .background(palette.primary.color, in: Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(BotL10n.scanPairingCode(effectiveLocale))
            }
            GetGoatLink()
                .frame(maxWidth: .infinity)
                .padding(.top, 4)
        }
        .padding(20)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
        .padding(.horizontal, 16)
        .padding(.top, 16)
    }
}

struct BotsConnectionCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let strip: BotsConnectionStrip
    var isRetrying: Bool = false
    /// Nil while the recovery destination has no registered screen: the button is hidden.
    let onRecover: (() -> Void)?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let recoveryLabel = BotsBodyState.localizedRecoveryLabel(strip.recovery, locale: effectiveLocale)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: strip.symbolName)
                    .font(.system(size: 18))
                    .foregroundStyle(palette.iconMuted.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text(strip.title)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(strip.message)
                        .font(.system(size: 13))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            if let onRecover {
            Button(action: onRecover) {
                HStack(spacing: 8) {
                    if isRetrying && strip.recovery.kind == .retry {
                        ProgressView()
                            .controlSize(.small)
                    }
                    Text(recoveryLabel)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .padding(.horizontal, 16)
                .frame(minHeight: 48)
                .background(palette.groupedCard.color, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isRetrying && strip.recovery.kind == .retry)
            .accessibilityLabel(recoveryLabel)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
        .padding(.horizontal, 16)
        .padding(.top, 16)
        .accessibilityElement(children: .contain)
    }
}

struct BotsPendingSkeleton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let bodyState: BotsPendingBody
    let showRecovery: Bool
    var isRetrying: Bool = false
    let onRecover: (() -> Void)?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let syncingText = bodyState.syncingLine == BotsBodyState.syncingLine
            ? BotsBodyState.localizedSyncingLine(locale: effectiveLocale)
            : bodyState.syncingLine
        VStack(spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                ForEach(0..<bodyState.facePlaceholders, id: \.self) { slot in
                    VStack(spacing: 10) {
                        Circle()
                            .fill(palette.groupedCard.color)
                            .frame(width: 66, height: 66)
                        Capsule()
                            .fill(palette.groupedCard.color)
                            .frame(width: 56, height: 12)
                        if slot > 0 {
                            Capsule()
                                .fill(palette.groupedCard.color)
                                .frame(width: 64, height: 36)
                        }
                    }
                    .frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .accessibilityHidden(true)
            Text(syncingText)
                .font(.system(size: 13))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
            if showRecovery, let recovery = bodyState.recovery, let onRecover {
                let recoveryLabel = BotsBodyState.localizedRecoveryLabel(recovery, locale: effectiveLocale)
                Button(action: onRecover) {
                    HStack(spacing: 8) {
                        if isRetrying && recovery.kind == .retry {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text(recoveryLabel)
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(palette.foreground.color)
                    }
                    .padding(.horizontal, 16)
                    .frame(minHeight: 48)
                    .background(palette.groupedCard.color, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(isRetrying && recovery.kind == .retry)
                .accessibilityLabel(recoveryLabel)
                .accessibilityIdentifier("bots-pending-recovery-button")
            }
        }
    }
}
