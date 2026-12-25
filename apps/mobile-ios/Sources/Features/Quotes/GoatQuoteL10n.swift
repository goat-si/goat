import Foundation

/// The words of a quoted message, in the nine languages of the bot chat.
enum GoatQuoteL10n {
    static func quotedMessage(_ l: Locale) -> String {
        BotL10n.text(l, en: "Quoted message", de: "Zitierte Nachricht", es: "Mensaje citado", fr: "Message cité", ja: "引用したメッセージ",
                     ko: "인용한 메시지", ptBR: "Mensagem citada", ru: "Процитированное сообщение", zh: "引用的消息")
    }

    static func removeQuote(_ l: Locale) -> String {
        BotL10n.text(l, en: "Remove quote", de: "Zitat entfernen", es: "Quitar cita", fr: "Retirer la citation", ja: "引用を取り消す",
                     ko: "인용 취소", ptBR: "Remover citação", ru: "Убрать цитату", zh: "取消引用")
    }

    static func showOriginal(_ l: Locale) -> String {
        BotL10n.text(l, en: "Shows the original message", de: "Zeigt die ursprüngliche Nachricht", es: "Muestra el mensaje original",
                     fr: "Affiche le message d’origine", ja: "元のメッセージを表示します", ko: "원래 메시지를 보여줍니다",
                     ptBR: "Mostra a mensagem original", ru: "Показывает исходное сообщение", zh: "显示原消息")
    }

    static func you(_ l: Locale) -> String {
        BotL10n.text(l, en: "You", de: "Du", es: "Tú", fr: "Vous", ja: "あなた", ko: "나", ptBR: "Você", ru: "Вы", zh: "你")
    }

    static func done(_ l: Locale) -> String {
        BotL10n.text(l, en: "Done", de: "Fertig", es: "Listo", fr: "Terminé", ja: "完了", ko: "완료", ptBR: "Concluído", ru: "Готово", zh: "完成")
    }

    /// A failed message with a quote cannot go back into a composer that holds another quote.
    static func composerHasQuote(_ l: Locale) -> String {
        BotL10n.text(l, en: "Send or remove the quote in the composer before you edit this message.",
                     de: "Sende oder entferne das Zitat im Eingabefeld, bevor du diese Nachricht bearbeitest.",
                     es: "Envía o quita la cita del cuadro de texto antes de editar este mensaje.",
                     fr: "Envoyez ou retirez la citation de la zone de saisie avant de modifier ce message.",
                     ja: "このメッセージを編集する前に、入力欄の引用を送信するか取り消してください。",
                     ko: "이 메시지를 수정하기 전에 입력창의 인용을 보내거나 취소하세요.",
                     ptBR: "Envie ou remova a citação do campo de texto antes de editar esta mensagem.",
                     ru: "Отправьте или уберите цитату в поле ввода, прежде чем изменять это сообщение.",
                     zh: "编辑此消息前，请先发送或取消输入框中的引用。")
    }

    /// What VoiceOver reads for the whole block. The title of a quote without an author is said once.
    static func spoken(author: String, excerpt: String, _ l: Locale) -> String {
        [quotedMessage(l), author == quotedMessage(l) ? "" : author, excerpt].filter { !$0.isEmpty }.joined(separator: ", ")
    }
}
