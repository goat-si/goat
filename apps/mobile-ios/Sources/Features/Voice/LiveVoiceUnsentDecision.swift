import SwiftUI

/// Under a work card whose Approve or Decline did not reach the computer. The card keeps its buttons for the next try.
struct LiveVoiceUnsentDecisionNote: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    static func text(_ locale: Locale) -> String {
        BotL10n.text(
            locale,
            en: "Not sent. Check the call and try again.",
            de: "Nicht gesendet. Prüfe den Anruf und versuche es erneut.",
            es: "No se ha enviado. Revisa la llamada e inténtalo de nuevo.",
            fr: "Non envoyé. Vérifiez l’appel et réessayez.",
            ja: "送信されませんでした。通話を確認して、もう一度お試しください。",
            ko: "보내지 못했어요. 통화를 확인하고 다시 시도하세요.",
            ptBR: "Não enviado. Verifique a chamada e tente novamente.",
            ru: "Не отправлено. Проверьте звонок и повторите попытку.",
            zh: "未发送。请检查通话后重试。"
        )
    }

    var body: some View {
        let text = Self.text(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Text(verbatim: text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.danger.color)
            .padding(.horizontal, 12)
            .onAppear { AccessibilityNotification.Announcement(text).post() }
    }
}
