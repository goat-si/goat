import SwiftUI

/// Shows the question of one composer. Closing it in any way but Agree is a no, and the draft stays.
struct AIDataConsentPrompt: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let scope: String
    var gate = AIDataConsentGate.shared

    func body(content: Content) -> some View {
        content
            .sheet(item: Binding(get: { gate.question(in: scope) }, set: { if $0 == nil { gate.answer(scope, agrees: false) } })) { question in
                AIDataConsentSheet(recipient: question.recipient) { gate.answer(scope, agrees: $0) }
                    .environment(\.goatPalette, palette)
            }
            .onDisappear { gate.answer(scope, agrees: false) }
    }
}

/// Asked before the first message or file goes to a computer's AI provider.
struct AIDataConsentSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let recipient: AIDataRecipient
    let onAnswer: (Bool) -> Void

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(AppStoreComplianceL10n.consentTitle(recipient.provider, language))
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityAddTraits(.isHeader)
                    Text(AppStoreComplianceL10n.consentBody(provider: recipient.provider, computer: recipient.computerName, language))
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    Text(AppStoreComplianceL10n.consentOnce(language))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Link(destination: LegalDocumentURL.privacy) {
                        Text(AppStoreComplianceL10n.privacyPolicy(language))
                            .font(.subheadline.weight(.medium))
                            .underline()
                            .foregroundStyle(palette.foreground.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 24)
                .padding(.top, 28)
            }
            .scrollBounceBehavior(.basedOnSize)
            VStack(spacing: 8) {
                GoatPrimaryButton(AppStoreComplianceL10n.agree(language), isFullWidth: true) { onAnswer(true) }
                GoatSecondaryButton(AppStoreComplianceL10n.notNow(language), isFullWidth: true) { onAnswer(false) }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 16)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .presentationDetents([.medium, .large])
    }
}
