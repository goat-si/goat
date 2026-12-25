import SwiftUI

/// Banner wired to `LegacyExpoSecureStoreMigrator` + `ProtectedDataGate` surfacing
/// Keychain cutover status and explicit Retry when locked/postponed/failed.
public struct KeychainCutoverMigrationBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    public let state: KeychainCutoverMigrationState
    public let onRetry: () -> Void

    public init(state: KeychainCutoverMigrationState, onRetry: @escaping () -> Void) {
        self.state = state
        self.onRetry = onRetry
    }

    public var body: some View {
        switch state {
        case .idle:
            EmptyView()
        case .waitingForDeviceUnlock:
            bannerCard(
                symbol: "lock.fill",
                tint: palette.warning.color,
                title: localized("Keychain locked for cutover"),
                detail: localized("Unlock your iPhone to finish migrating paired hosts from GOAT 2 React Native."),
                showRetry: true
            )
        case .migrating:
            HStack(spacing: 10) {
                ProgressView().tint(palette.primary.color)
                Text(localized("Checking legacy Keychain items..."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .completed(let report):
            if !report.migratedKeys.isEmpty {
                bannerCard(
                    symbol: "checkmark.shield",
                    tint: palette.icon.color,
                    title: localized("Keychain cutover complete"),
                    detail: report.summaryText,
                    showRetry: false
                )
            }
        case .postponed(let report):
            bannerCard(
                symbol: "clock.badge.exclamationmark",
                tint: palette.warning.color,
                title: localized("Cutover migration postponed"),
                detail: report.summaryText,
                showRetry: true
            )
        case .failed(let message):
            bannerCard(
                symbol: "exclamationmark.triangle",
                tint: palette.danger.color,
                title: localized("Keychain cutover needs retry"),
                detail: message,
                showRetry: true
            )
        }
    }

    private func bannerCard(
        symbol: String,
        tint: Color,
        title: String,
        detail: String,
        showRetry: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: symbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(tint)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(detail)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 4)
            }
            if showRetry {
                GoatCardActionButton(
                    GoatL10n.string(.pairingRetryMigration, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                    systemImage: "arrow.clockwise",
                    action: onRetry
                )
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}
