import Foundation

/// The words on the buttons, as the app's catalog has them (inbox_approve, inbox_deny, thread_status_stop, action_open). The
/// catalog itself would add megabytes to the extension.
enum WidgetActionWord {
    case approve, deny, stop, open

    private static let words: [WidgetActionWord: [String: String]] = [
        .approve: ["de": "Genehmigen", "en": "Approve", "es": "Aprobar", "fr": "Approuver", "ja": "承認", "ko": "승인", "pt": "Aprovar", "ru": "Одобрить", "zh": "批准"],
        .deny: ["de": "Ablehnen", "en": "Deny", "es": "Denegar", "fr": "Refuser", "ja": "拒否", "ko": "거절", "pt": "Recusar", "ru": "Отклонить", "zh": "拒绝"],
        .stop: ["de": "Stoppen", "en": "Stop", "es": "Detener", "fr": "Arrêter", "ja": "停止", "ko": "중지", "pt": "Parar", "ru": "Остановить", "zh": "停止"],
        .open: ["de": "Öffnen", "en": "Open", "es": "Abrir", "fr": "Ouvrir", "ja": "開く", "ko": "열기", "pt": "Abrir", "ru": "Открыть", "zh": "打开"],
    ]

    func text(for locale: Locale) -> String {
        let words = Self.words[self] ?? [:]
        return words[locale.language.languageCode?.identifier ?? "en"] ?? words["en"] ?? ""
    }
}
