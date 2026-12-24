import Foundation

/// Words for the requests only the person can finish, and for changing a queued message.
extension BotL10n {
    static func requestAnswerFailed(_ locale: Locale) -> String {
        text(locale, en: "Could not send your answer. Check the connection and try again.",
             de: "Deine Antwort konnte nicht gesendet werden. Prüfe die Verbindung und versuche es erneut.",
             es: "No se pudo enviar tu respuesta. Comprueba la conexión e inténtalo de nuevo.",
             fr: "Impossible d’envoyer votre réponse. Vérifiez la connexion et réessayez.",
             ja: "回答を送信できませんでした。接続を確認して、もう一度お試しください。",
             ko: "답변을 보내지 못했습니다. 연결을 확인한 뒤 다시 시도하세요.",
             ptBR: "Não foi possível enviar sua resposta. Verifique a conexão e tente novamente.",
             ru: "Не удалось отправить ответ. Проверьте подключение и повторите попытку.",
             zh: "无法发送你的回答。请检查连接后重试。")
    }

    static func requestNotSupported(_ locale: Locale) -> String {
        text(locale, en: "This version of the app cannot answer this request. Answer it on your computer, or dismiss it.",
             de: "Diese App-Version kann diese Anfrage nicht beantworten. Beantworte sie an deinem Computer oder verwirf sie.",
             es: "Esta versión de la app no puede responder a esta solicitud. Respóndela en tu ordenador o descártala.",
             fr: "Cette version de l’app ne peut pas répondre à cette demande. Répondez-y sur votre ordinateur ou ignorez-la.",
             ja: "このバージョンのアプリでは、このリクエストに回答できません。コンピューターで回答するか、閉じてください。",
             ko: "이 앱 버전에서는 이 요청에 답할 수 없습니다. 컴퓨터에서 답하거나 닫아 주세요.",
             ptBR: "Esta versão do app não consegue responder a esta solicitação. Responda no computador ou dispense-a.",
             ru: "Эта версия приложения не может ответить на запрос. Ответьте на компьютере или закройте его.",
             zh: "此版本的应用无法回答这个请求。请在电脑上回答，或将其关闭。")
    }

    static func queuedEditTitle(_ locale: Locale) -> String {
        text(locale, en: "Editing a queued message", de: "Nachricht in der Warteschlange bearbeiten",
             es: "Editando un mensaje en cola", fr: "Modification d’un message en file d’attente",
             ja: "待機中のメッセージを編集中", ko: "대기 중인 메시지 수정", ptBR: "Editando uma mensagem na fila",
             ru: "Изменение сообщения в очереди", zh: "正在编辑排队中的消息")
    }

    static func queuedEditKeepsFiles(_ count: Int, _ locale: Locale) -> String {
        text(locale, en: "Attached files stay: \(count)", de: "Angehängte Dateien bleiben: \(count)",
             es: "Se conservan los archivos adjuntos: \(count)", fr: "Fichiers joints conservés : \(count)",
             ja: "添付ファイルはそのまま: \(count)", ko: "첨부 파일 \(count)개 유지", ptBR: "Anexos mantidos: \(count)",
             ru: "Вложения останутся: \(count)", zh: "保留的附件：\(count)")
    }

    static func queuedEditTooLate(_ locale: Locale) -> String {
        text(locale, en: "The bot already started on this message. Send your text as a new message.",
             de: "Der Bot arbeitet bereits an dieser Nachricht. Sende deinen Text als neue Nachricht.",
             es: "El bot ya empezó con este mensaje. Envía tu texto como un mensaje nuevo.",
             fr: "Le bot a déjà commencé à traiter ce message. Envoyez votre texte comme nouveau message.",
             ja: "ボットはすでにこのメッセージの処理を始めています。新しいメッセージとして送信してください。",
             ko: "봇이 이미 이 메시지를 처리하기 시작했습니다. 새 메시지로 보내 주세요.",
             ptBR: "O bot já começou a tratar desta mensagem. Envie seu texto como uma nova mensagem.",
             ru: "Бот уже начал работать над этим сообщением. Отправьте текст новым сообщением.",
             zh: "机器人已开始处理这条消息。请将你的文字作为新消息发送。")
    }

    static func queuedEditConflict(_ locale: Locale) -> String {
        text(locale, en: "The queue changed on another device. Check the message, then send again.",
             de: "Die Warteschlange wurde auf einem anderen Gerät geändert. Prüfe die Nachricht und sende sie erneut.",
             es: "La cola cambió en otro dispositivo. Revisa el mensaje y envíalo de nuevo.",
             fr: "La file d’attente a changé sur un autre appareil. Vérifiez le message, puis renvoyez-le.",
             ja: "別のデバイスでキューが変更されました。メッセージを確認して、もう一度送信してください。",
             ko: "다른 기기에서 대기열이 변경되었습니다. 메시지를 확인한 뒤 다시 보내세요.",
             ptBR: "A fila mudou em outro dispositivo. Confira a mensagem e envie de novo.",
             ru: "Очередь изменена на другом устройстве. Проверьте сообщение и отправьте его снова.",
             zh: "队列已在其他设备上更改。请检查消息，然后重新发送。")
    }
    static func savedMessages(_ locale: Locale) -> String {
        text(locale, en: "Showing saved messages. New ones follow when the computer answers.",
             de: "Gespeicherte Nachrichten. Neue folgen, sobald der Computer antwortet.",
             es: "Mostrando mensajes guardados. Los nuevos llegarán cuando el ordenador responda.",
             fr: "Messages enregistrés. Les nouveaux arriveront quand l’ordinateur répondra.",
             ja: "保存済みのメッセージを表示しています。コンピューターが応答すると新しいメッセージが届きます。",
             ko: "저장된 메시지를 표시하고 있습니다. 컴퓨터가 응답하면 새 메시지가 표시됩니다.",
             ptBR: "Mostrando mensagens salvas. As novas chegam quando o computador responder.",
             ru: "Показаны сохранённые сообщения. Новые появятся, когда компьютер ответит.",
             zh: "正在显示已保存的消息。电脑响应后会显示新消息。")
    }
}
