import Foundation

/// Formats internal host routine errors into honest, concise, user-facing copy in all nine app languages.
public enum GoatBotRoutineErrorFormatter {
    public static func isUnconfirmedError(_ raw: String?) -> Bool {
        guard let raw else { return false }
        let lower = raw.lowercased()
        return lower.contains("could not confirm") || lower.contains("stays due") || lower.contains("unconfirmed")
    }

    public static func localizedSummary(_ raw: String?, locale: Locale) -> String {
        guard let raw else { return "" }
        let firstLine = raw.split(separator: "\n").first.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        guard !firstLine.isEmpty else { return "" }
        let lower = firstLine.lowercased()

        let hasAttachmentIssue = lower.contains("nonportable or excessive attachment")
            || lower.contains("excessive attachment")
            || lower.contains("nonportable attachment")
        let hasUnconfirmed = isUnconfirmedError(firstLine)

        if hasUnconfirmed && hasAttachmentIssue {
            return BotL10n.text(
                locale, en: "Hub couldn't confirm run · Attachment too large or unsupported",
                de: "Hub konnte die Ausführung nicht bestätigen · Anhang zu groß oder nicht unterstützt",
                es: "El hub no pudo confirmar la ejecución · Adjunto demasiado grande o no compatible",
                fr: "Le hub n’a pas pu confirmer l’exécution · Pièce jointe trop volumineuse ou non prise en charge",
                ja: "ハブが実行を確認できませんでした · 添付ファイルが大きすぎるか非対応です", ko: "허브에서 실행을 확인하지 못했습니다 · 첨부 파일 용량 초과 또는 미지원",
                ptBR: "O hub não conseguiu confirmar a execução · Anexo grande demais ou incompatível",
                ru: "Хаб не смог подтвердить запуск · Вложение слишком большое или не поддерживается",
                zh: "Hub 无法确认运行 · 附件过大或不受支持")
        }
        if hasAttachmentIssue {
            return BotL10n.text(
                locale, en: "Attachment too large or unsupported", de: "Anhang zu groß oder nicht unterstützt",
                es: "Adjunto demasiado grande o no compatible",
                fr: "Pièce jointe trop volumineuse ou non prise en charge", ja: "添付ファイルが大きすぎるか非対応です",
                ko: "첨부 파일 용량 초과 또는 지원되지 않는 형식입니다", ptBR: "Anexo grande demais ou incompatível",
                ru: "Вложение слишком большое или не поддерживается", zh: "附件过大或不受支持")
        }
        if hasUnconfirmed {
            // Preserve any specific reason after `stays due:` while stripping internal prefix.
            if let colonRange = firstLine.range(of: "stays due:", options: .caseInsensitive) {
                let reason = String(firstLine[colonRange.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !reason.isEmpty {
                    return BotL10n.text(
                        locale, en: "Hub couldn't confirm run · \(reason)",
                        de: "Hub konnte die Ausführung nicht bestätigen · \(reason)",
                        es: "El hub no pudo confirmar la ejecución · \(reason)",
                        fr: "Le hub n’a pas pu confirmer l’exécution · \(reason)", ja: "ハブが実行を確認できませんでした · \(reason)",
                        ko: "허브에서 실행을 확인하지 못했습니다 · \(reason)",
                        ptBR: "O hub não conseguiu confirmar a execução · \(reason)",
                        ru: "Хаб не смог подтвердить запуск · \(reason)", zh: "Hub 无法确认运行 · \(reason)")
                }
            }
            return BotL10n.text(
                locale, en: "Hub couldn't confirm this run; it will retry",
                de: "Hub konnte diese Ausführung nicht bestätigen und versucht es erneut",
                es: "El hub no pudo confirmar esta ejecución y volverá a intentarlo",
                fr: "Le hub n’a pas pu confirmer cette exécution et va réessayer", ja: "ハブが実行を確認できなかったため、再試行します",
                ko: "허브에서 실행을 확인하지 못해 다시 실행 예정입니다",
                ptBR: "O hub não conseguiu confirmar esta execução e tentará novamente",
                ru: "Хаб не смог подтвердить этот запуск и повторит попытку", zh: "Hub 无法确认本次运行，将重试")
        }
        return firstLine
    }
}
