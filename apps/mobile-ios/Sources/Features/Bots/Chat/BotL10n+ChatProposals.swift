import Foundation

/// Bot proposal card copy.
extension BotL10n {
    static func chatProposalBadge(_ l: Locale) -> String {
        text(
            l, en: "Bot proposal", de: "Bot-Vorschlag", es: "Propuesta de bot", fr: "Proposition de bot", ja: "ボットの提案",
            ko: "새 봇 제안", ptBR: "Proposta de bot", ru: "Предложение бота", zh: "机器人提议"
        )
    }

    static func chatProposalInstructions(_ l: Locale) -> String {
        text(
            l, en: "Instructions", de: "Anweisungen", es: "Instrucciones", fr: "Instructions", ja: "指示", ko: "지침",
            ptBR: "Instruções", ru: "Инструкции", zh: "指令"
        )
    }

    static func chatProposalShowInstructions(_ l: Locale) -> String {
        text(
            l, en: "Show instructions", de: "Anweisungen anzeigen", es: "Mostrar instrucciones",
            fr: "Afficher les instructions", ja: "指示を表示", ko: "지침 보기", ptBR: "Mostrar instruções", ru: "Показать инструкции",
            zh: "显示指令"
        )
    }

    static func chatProposalHideInstructions(_ l: Locale) -> String {
        text(
            l, en: "Hide instructions", de: "Anweisungen ausblenden", es: "Ocultar instrucciones",
            fr: "Masquer les instructions", ja: "指示を隠す", ko: "지침 숨기기", ptBR: "Ocultar instruções", ru: "Скрыть инструкции",
            zh: "隐藏指令"
        )
    }

    static func chatProposalAccept(_ l: Locale) -> String {
        text(
            l, en: "Accept", de: "Annehmen", es: "Aceptar", fr: "Accepter", ja: "承諾", ko: "수락", ptBR: "Aceitar",
            ru: "Принять", zh: "接受"
        )
    }

    static func chatProposalDismiss(_ l: Locale) -> String {
        text(
            l, en: "Dismiss", de: "Ablehnen", es: "Descartar", fr: "Refuser", ja: "却下", ko: "거절", ptBR: "Dispensar",
            ru: "Отклонить", zh: "忽略"
        )
    }

    static func chatProposalLater(_ l: Locale) -> String {
        text(
            l, en: "Later", de: "Später", es: "Más tarde", fr: "Plus tard", ja: "後で", ko: "나중에", ptBR: "Mais tarde",
            ru: "Позже", zh: "稍后"
        )
    }

    static func chatProposalDeferred(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "\(name) proposal deferred", de: "Vorschlag \(name) zurückgestellt", es: "Propuesta de \(name) pospuesta",
            fr: "Proposition \(name) reportée", ja: "\(name) の提案を後回しにしました", ko: "\(name) 제안 보류됨",
            ptBR: "Proposta de \(name) adiada", ru: "Предложение «\(name)» отложено", zh: "已暂缓 \(name) 提议"
        )
    }

    static func chatProposalShow(_ l: Locale) -> String {
        text(
            l, en: "Show", de: "Anzeigen", es: "Mostrar", fr: "Afficher", ja: "表示", ko: "다시 보기", ptBR: "Mostrar",
            ru: "Показать", zh: "查看"
        )
    }

    static func chatProposalAccepted(_ l: Locale) -> String {
        text(
            l, en: "Accepted", de: "Angenommen", es: "Aceptada", fr: "Acceptée", ja: "承諾済み", ko: "수락됨", ptBR: "Aceita",
            ru: "Принято", zh: "已接受"
        )
    }

    static func chatProposalDismissed(_ l: Locale) -> String {
        text(
            l, en: "Dismissed", de: "Abgelehnt", es: "Descartada", fr: "Refusée", ja: "却下済み", ko: "거절됨", ptBR: "Dispensada",
            ru: "Отклонено", zh: "已忽略"
        )
    }

    static func chatProposalExpired(_ l: Locale) -> String {
        text(
            l, en: "Expired", de: "Abgelaufen", es: "Caducada", fr: "Expirée", ja: "期限切れ", ko: "만료됨", ptBR: "Expirada",
            ru: "Срок истёк", zh: "已过期"
        )
    }

    static func chatProposalResolved(_ l: Locale) -> String {
        text(
            l, en: "Resolved", de: "Erledigt", es: "Resuelta", fr: "Traitée", ja: "処理済み", ko: "처리됨", ptBR: "Resolvida",
            ru: "Обработано", zh: "已处理"
        )
    }

    static func chatProposalAwaitingReview(_ l: Locale) -> String {
        text(
            l, en: "Awaiting review", de: "Wartet auf Prüfung", es: "Pendiente de revisión", fr: "En attente d’examen",
            ja: "確認待ち", ko: "검토 대기 중", ptBR: "Aguardando revisão", ru: "Ожидает проверки", zh: "等待审核"
        )
    }

    static func chatProposalResolveFailed(_ l: Locale) -> String {
        text(
            l, en: "Couldn't resolve proposal", de: "Vorschlag konnte nicht bearbeitet werden",
            es: "No se pudo resolver la propuesta", fr: "Impossible de traiter la proposition", ja: "提案を処理できませんでした",
            ko: "제안을 처리하지 못했습니다", ptBR: "Não foi possível resolver a proposta", ru: "Не удалось обработать предложение",
            zh: "无法处理提议"
        )
    }
}
