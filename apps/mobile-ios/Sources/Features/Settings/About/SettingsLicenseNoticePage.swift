import SwiftUI

/// One license notice. RN SettingsOpenSourceLicenseRouteScreen (SettingsOpenSourceLicensesRouteScreen.tsx:209-273).
public struct SettingsLicenseNoticePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsLicensesViewModel
    private let entryKey: String

    public init(model: SettingsLicensesViewModel, entryKey: String) {
        self.model = model
        self.entryKey = entryKey
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        let notice = model.notice(for: entryKey, locale: effectiveLocale)
        Group {
            if notice.isUnavailable {
                Text(GoatL10n.sourceText("This license notice is unavailable.", locale: effectiveLocale))
                    .font(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .padding(24)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        Text(notice.title)
                            .font(.title2.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                        Text(notice.subtitle)
                            .font(.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                        if let source = notice.projectSource {
                            Button { model.openProjectSource(source) } label: {
                                HStack(spacing: 6) {
                                    Text(GoatL10n.sourceText("Project source", locale: effectiveLocale)).font(.body.weight(.medium))
                                    Image(systemName: "arrow.up.right").font(.footnote.weight(.semibold))
                                }
                                .frame(minHeight: 48, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(palette.focus.color)
                            .accessibilityAddTraits(.isLink)
                            .accessibilityHint(GoatL10n.sourceText("Opens the project website", locale: effectiveLocale))
                        }
                        Text(notice.noticeText)
                            .font(.body.monospaced())
                            .foregroundStyle(palette.foreground.color)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(16)
                            .background(palette.card.color)
                            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                    }
                    .padding(20)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settingsOpenSourceLicense.localizedTitle(locale: effectiveLocale))
        .modifier(SettingsDeviceIOSChrome())
    }
}
