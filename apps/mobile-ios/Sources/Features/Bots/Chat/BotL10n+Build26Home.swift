import Foundation

extension BotL10n {
    public static func unknownTime(_ locale: Locale) -> String {
        text(locale, en: "Unknown time", de: "Unbekannte Zeit", es: "Hora desconocida", fr: "Heure inconnue", ja: "時刻不明", ko: "시간을 알 수 없음", ptBR: "Hora desconhecida", ru: "Время неизвестно", zh: "时间未知")
    }

    public static func chatFileTooLarge(_ name: String, _ limitMB: Int, _ locale: Locale) -> String {
        text(locale, en: "\(name) is larger than the \(limitMB) MB file limit.", de: "\(name) ist größer als das Dateilimit von \(limitMB) MB.", es: "\(name) supera el límite de archivos de \(limitMB) MB.", fr: "\(name) dépasse la limite de fichier de \(limitMB) Mo.", ja: "\(name)はファイル上限の\(limitMB) MBを超えています。", ko: "\(name)은(는) 파일 제한 \(limitMB)MB를 초과합니다.", ptBR: "\(name) excede o limite de arquivo de \(limitMB) MB.", ru: "\(name) превышает лимит файла в \(limitMB) МБ.", zh: "\(name)超过了\(limitMB) MB的文件上限。")
    }

}

extension GoatBotHomeL10n {
    public static func chatTabRename(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Rename chat", de: "Chat umbenennen", es: "Cambiar nombre del chat", fr: "Renommer le chat", ja: "チャット名を変更", ko: "대화 이름 바꾸기", ptBR: "Renomear chat", ru: "Переименовать чат", zh: "重命名聊天")
    }

    public static func chatTabNamePlaceholder(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Chat name", de: "Chatname", es: "Nombre del chat", fr: "Nom du chat", ja: "チャット名", ko: "대화 이름", ptBR: "Nome do chat", ru: "Название чата", zh: "聊天名称")
    }

    public static func chatTabNameEmpty(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Enter a chat name.", de: "Gib einen Chatnamen ein.", es: "Escribe un nombre para el chat.", fr: "Saisissez un nom de chat.", ja: "チャット名を入力してください。", ko: "대화 이름을 입력하세요.", ptBR: "Digite um nome para o chat.", ru: "Введите название чата.", zh: "请输入聊天名称。")
    }

    public static func chatTabNameTooLong(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Chat names can be up to 200 characters.", de: "Chatnamen dürfen bis zu 200 Zeichen lang sein.", es: "Los nombres de chat pueden tener hasta 200 caracteres.", fr: "Les noms de chat peuvent contenir jusqu’à 200 caractères.", ja: "チャット名は200文字以内です。", ko: "대화 이름은 200자까지 입력할 수 있어요.", ptBR: "Os nomes de chat podem ter até 200 caracteres.", ru: "Название чата может содержать не более 200 символов.", zh: "聊天名称最多200个字符。")
    }

    public static func chatTabRenameFailed(_ reason: String, _ locale: Locale) -> String {
        let detail = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        return BotL10n.text(locale, en: "Could not rename the chat. \(detail)", de: "Der Chat konnte nicht umbenannt werden. \(detail)", es: "No se pudo cambiar el nombre del chat. \(detail)", fr: "Impossible de renommer le chat. \(detail)", ja: "チャット名を変更できませんでした。\(detail)", ko: "대화 이름을 변경하지 못했어요. \(detail)", ptBR: "Não foi possível renomear o chat. \(detail)", ru: "Не удалось переименовать чат. \(detail)", zh: "无法重命名聊天。\(detail)")
    }

    public static func workKindCoding(locale: Locale) -> String {
        BotL10n.text(locale, en: "Coding", de: "Programmieren", es: "Programación", fr: "Code", ja: "コーディング", ko: "코딩", ptBR: "Código", ru: "Код", zh: "编程")
    }

    public static func workKindChore(locale: Locale) -> String {
        BotL10n.text(locale, en: "Chore", de: "Aufgabe", es: "Tarea", fr: "Tâche", ja: "雑務", ko: "일반 작업", ptBR: "Tarefa", ru: "Задача", zh: "杂务")
    }

    public static func workStatusNeedsYou(locale: Locale) -> String {
        BotL10n.text(locale, en: "Needs you", de: "Deine Antwort nötig", es: "Necesita tu atención", fr: "Votre intervention est nécessaire", ja: "対応が必要", ko: "확인이 필요해요", ptBR: "Precisa de você", ru: "Требуется ваше участие", zh: "需要你的处理")
    }

    public static func workStatusWorking(locale: Locale) -> String {
        BotL10n.text(locale, en: "Working", de: "In Arbeit", es: "En curso", fr: "En cours", ja: "作業中", ko: "작업 중", ptBR: "Em andamento", ru: "В работе", zh: "进行中")
    }

    public static func workStatusFailed(locale: Locale) -> String {
        BotL10n.text(locale, en: "Failed", de: "Fehlgeschlagen", es: "Falló", fr: "Échec", ja: "失敗", ko: "실패", ptBR: "Falhou", ru: "Ошибка", zh: "失败")
    }

    public static func workStatusDone(locale: Locale) -> String {
        BotL10n.text(locale, en: "Done", de: "Fertig", es: "Completado", fr: "Terminé", ja: "完了", ko: "완료", ptBR: "Concluído", ru: "Готово", zh: "完成")
    }
}
