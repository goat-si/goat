import Foundation

/// Delivery, attachment and question copy of Bot Chat.
extension BotL10n {
    static func chatRejectionNotAccepted(_ botName: String, _ l: Locale) -> String {
        text(
            l, en: "\(botName) did not accept this message", de: "\(botName) hat diese Nachricht nicht angenommen",
            es: "\(botName) no aceptó este mensaje", fr: "\(botName) n’a pas accepté ce message",
            ja: "\(botName) はこのメッセージを受け付けませんでした", ko: "\(botName)이(가) 이 메시지를 받지 않았습니다",
            ptBR: "\(botName) não aceitou esta mensagem", ru: "\(botName) не принял это сообщение", zh: "\(botName) 未接受此消息"
        )
    }

    static func chatRejectionTooLarge(_ l: Locale) -> String {
        text(
            l, en: "Message is larger than 64 KB. Shorten it and send again.",
            de: "Die Nachricht ist größer als 64 KB. Bitte kürzen und erneut senden.",
            es: "El mensaje supera los 64 KB. Acórtalo y vuelve a enviarlo.",
            fr: "Le message dépasse 64 Ko. Raccourcissez-le et renvoyez-le.", ja: "メッセージが 64 KB を超えています。短くしてもう一度送信してください。",
            ko: "메시지가 64KB보다 큽니다. 줄여서 다시 보내세요.", ptBR: "A mensagem tem mais de 64 KB. Encurte-a e envie novamente.",
            ru: "Сообщение больше 64 КБ. Сократите его и отправьте снова.", zh: "消息超过 64 KB。请缩短后重新发送。"
        )
    }

    static func chatRejectionAttachmentExpired(_ l: Locale) -> String {
        text(
            l, en: "Attachment expired. Please re-attach the file.",
            de: "Der Anhang ist abgelaufen. Bitte die Datei erneut anhängen.",
            es: "El adjunto ha caducado. Vuelve a adjuntar el archivo.",
            fr: "La pièce jointe a expiré. Veuillez joindre à nouveau le fichier.", ja: "添付ファイルの有効期限が切れました。もう一度添付してください。",
            ko: "첨부 파일이 만료되었습니다. 파일을 다시 첨부해 주세요.", ptBR: "O anexo expirou. Anexe o arquivo novamente.",
            ru: "Срок действия вложения истёк. Прикрепите файл ещё раз.", zh: "附件已过期。请重新添加文件。"
        )
    }

    static func chatFailureConnection(_ l: Locale) -> String {
        text(
            l, en: "Lost connection to the computer.", de: "Verbindung zum Computer verloren.",
            es: "Se perdió la conexión con el equipo.", fr: "Connexion à l’ordinateur perdue.", ja: "コンピューターとの接続が切れました。",
            ko: "컴퓨터와의 연결이 끊어졌습니다.", ptBR: "A conexão com o computador foi perdida.", ru: "Связь с компьютером потеряна.",
            zh: "与电脑的连接已断开。"
        )
    }

    static func chatFailurePreparing(_ l: Locale) -> String {
        text(
            l, en: "The bot is still getting ready.", de: "Der Bot wird noch vorbereitet.",
            es: "El bot aún se está preparando.", fr: "Le bot est encore en cours de préparation.", ja: "ボットはまだ準備中です。",
            ko: "봇이 아직 준비 중입니다.", ptBR: "O bot ainda está se preparando.", ru: "Бот ещё готовится.", zh: "机器人仍在准备中。"
        )
    }

    static func chatFailureProvider(_ l: Locale) -> String {
        text(
            l, en: "The provider is unavailable.", de: "Der Anbieter ist nicht verfügbar.",
            es: "El proveedor no está disponible.", fr: "Le fournisseur est indisponible.", ja: "プロバイダーを利用できません。",
            ko: "제공업체를 사용할 수 없습니다.", ptBR: "O provedor está indisponível.", ru: "Провайдер недоступен.", zh: "服务提供商不可用。"
        )
    }

    static func chatFailureRejected(_ l: Locale) -> String {
        text(
            l, en: "The computer rejected the message.", de: "Der Computer hat die Nachricht abgelehnt.",
            es: "El equipo rechazó el mensaje.", fr: "L’ordinateur a refusé le message.", ja: "コンピューターがメッセージを拒否しました。",
            ko: "컴퓨터가 메시지를 거부했습니다.", ptBR: "O computador recusou a mensagem.", ru: "Компьютер отклонил сообщение.",
            zh: "电脑拒绝了该消息。"
        )
    }

    static func chatFailureUnknownDelivery(_ l: Locale) -> String {
        text(
            l, en: "Could not confirm delivery.", de: "Zustellung konnte nicht bestätigt werden.",
            es: "No se pudo confirmar la entrega.", fr: "Impossible de confirmer la distribution.", ja: "配信を確認できませんでした。",
            ko: "전송 여부를 확인할 수 없습니다.", ptBR: "Não foi possível confirmar a entrega.", ru: "Не удалось подтвердить доставку.",
            zh: "无法确认是否送达。"
        )
    }

    static func chatReceiptQueued(_ l: Locale) -> String {
        text(
            l, en: "Waiting to send", de: "Wartet auf Versand", es: "Esperando para enviar", fr: "En attente d’envoi",
            ja: "送信待ち", ko: "전송 대기 중", ptBR: "Aguardando envio", ru: "Ожидает отправки", zh: "等待发送"
        )
    }

    static func chatReceiptSending(_ l: Locale) -> String {
        text(
            l, en: "Sending…", de: "Wird gesendet…", es: "Enviando…", fr: "Envoi…", ja: "送信中…", ko: "보내는 중…",
            ptBR: "Enviando…", ru: "Отправка…", zh: "正在发送…"
        )
    }

    static func chatReceiptSent(_ l: Locale) -> String {
        text(
            l, en: "Sent", de: "Gesendet", es: "Enviado", fr: "Envoyé", ja: "送信済み", ko: "보냄", ptBR: "Enviada",
            ru: "Отправлено", zh: "已发送"
        )
    }

    static func chatReceiptDelivered(_ l: Locale) -> String {
        text(
            l, en: "Delivered", de: "Zugestellt", es: "Entregado", fr: "Distribué", ja: "配信済み", ko: "전달됨", ptBR: "Entregue",
            ru: "Доставлено", zh: "已送达"
        )
    }

    static func chatReceiptRead(_ time: String, _ l: Locale) -> String {
        text(
            l, en: "Read \(time)", de: "Gelesen \(time)", es: "Leído \(time)", fr: "Lu \(time)", ja: "既読 \(time)",
            ko: "\(time) 읽음", ptBR: "Lida \(time)", ru: "Прочитано \(time)", zh: "已读 \(time)"
        )
    }

    static func chatAttachmentLimit(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "You can attach up to \(count) files per message.",
            de: "Maximale Anzahl Dateien pro Nachricht: \(count).", es: "Máximo de archivos por mensaje: \(count).",
            fr: "Nombre maximal de fichiers par message : \(count).", ja: "1 件のメッセージに添付できるファイルは最大 \(count) 件です。",
            ko: "메시지 하나에 파일을 최대 \(count)개까지 첨부할 수 있습니다.", ptBR: "Máximo de arquivos por mensagem: \(count).",
            ru: "Максимум файлов в одном сообщении: \(count).", zh: "每条消息最多可添加 \(count) 个文件。"
        )
    }

    static func chatImageTooLarge(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "'\(name)' exceeds the 10 MB attachment limit.",
            de: "„\(name)“ überschreitet die Anhangsgrenze von 10 MB.",
            es: "«\(name)» supera el límite de 10 MB para adjuntos.",
            fr: "« \(name) » dépasse la limite de 10 Mo pour les pièces jointes.", ja: "「\(name)」は添付の上限 10 MB を超えています。",
            ko: "'\(name)' 파일이 첨부 한도 10MB를 넘습니다.", ptBR: "'\(name)' excede o limite de anexo de 10 MB.",
            ru: "«\(name)» превышает лимит вложения в 10 МБ.", zh: "“\(name)”超过了 10 MB 的附件上限。"
        )
    }

    static func chatQuestionSubmitFailed(_ l: Locale) -> String {
        text(
            l, en: "Could not send answer.", de: "Antwort konnte nicht gesendet werden.",
            es: "No se pudo enviar la respuesta.", fr: "Impossible d’envoyer la réponse.", ja: "回答を送信できませんでした。",
            ko: "답변을 보내지 못했습니다.", ptBR: "Não foi possível enviar a resposta.", ru: "Не удалось отправить ответ.",
            zh: "无法发送回答。"
        )
    }

    static func chatQuestionDismissFailed(_ l: Locale) -> String {
        text(
            l, en: "Could not dismiss the question.", de: "Frage konnte nicht verworfen werden.",
            es: "No se pudo descartar la pregunta.", fr: "Impossible d’ignorer la question.", ja: "質問を閉じられませんでした。",
            ko: "질문을 닫지 못했습니다.", ptBR: "Não foi possível dispensar a pergunta.", ru: "Не удалось отклонить вопрос.",
            zh: "无法忽略该问题。"
        )
    }

    static func chatDecisionRequired(_ l: Locale) -> String {
        text(
            l, en: "Decision required", de: "Entscheidung erforderlich", es: "Se necesita una decisión",
            fr: "Décision requise", ja: "判断が必要です", ko: "결정이 필요합니다", ptBR: "Decisão necessária", ru: "Требуется решение",
            zh: "需要决定"
        )
    }

    static func chatInputRequested(_ l: Locale) -> String {
        text(
            l, en: "Input requested", de: "Eingabe angefragt", es: "Se solicita información", fr: "Saisie demandée",
            ja: "入力が求められています", ko: "입력이 필요합니다", ptBR: "Informação solicitada", ru: "Требуется ввод", zh: "需要输入"
        )
    }
}
