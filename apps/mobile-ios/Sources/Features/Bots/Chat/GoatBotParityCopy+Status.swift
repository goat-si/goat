import Foundation

extension GoatBotParityCopy {
    // MARK: Delegated approvals and the held queue

    var openWorker: String {
        BotL10n.text(locale, en: "Open worker", de: "Worker-Thread öffnen", es: "Abrir hilo de trabajo",
                     fr: "Ouvrir la conversation de travail", ja: "作業スレッドを開く", ko: "작업 스레드 열기",
                     ptBR: "Abrir conversa de trabalho", ru: "Открыть рабочий тред", zh: "打开工作线程")
    }
    var cutRequest: String {
        BotL10n.text(locale,
                     en: "Only the first 4,000 characters are shown. Open the worker to read the whole request and answer it.",
                     de: "Nur die ersten 4.000 Zeichen werden angezeigt. Den Worker-Thread öffnen, um die ganze Anfrage zu lesen und zu beantworten.",
                     es: "Solo se muestran los primeros 4000 caracteres. Abre el hilo de trabajo para leer la solicitud completa y responderla.",
                     fr: "Seuls les 4 000 premiers caractères sont affichés. Ouvrez la conversation de travail pour lire la demande entière et y répondre.",
                     ja: "最初の 4,000 文字のみ表示しています。作業スレッドを開いてリクエスト全体を読み、回答してください。",
                     ko: "처음 4,000자만 표시됩니다. 작업 스레드를 열어 전체 요청을 읽고 답하세요.",
                     ptBR: "Somente os primeiros 4.000 caracteres são exibidos. Abra a conversa de trabalho para ler a solicitação inteira e responder.",
                     ru: "Показаны только первые 4000 символов. Откройте рабочий тред, чтобы прочитать весь запрос и ответить на него.",
                     zh: "仅显示前 4,000 个字符。打开工作线程以阅读完整请求并作答。")
    }
    func moreWaiting(_ title: String) -> String {
        BotL10n.text(locale,
                     en: "\(title) is waiting for your approval",
                     de: "\(title) wartet auf deine Genehmigung",
                     es: "\(title) está esperando tu aprobación",
                     fr: "\(title) attend votre approbation",
                     ja: "\(title) が承認を待っています",
                     ko: "\(title)이(가) 승인을 기다리고 있습니다",
                     ptBR: "\(title) está aguardando sua aprovação",
                     ru: "\(title) ждёт вашего одобрения",
                     zh: "\(title) 正在等待你的批准")
    }
    var waitingInQueue: String {
        BotL10n.text(locale, en: "Waiting in the queue", de: "Wartet in der Warteschlange", es: "Esperando en la cola",
                     fr: "En attente dans la file", ja: "キューで待機中", ko: "대기열에서 기다리는 중",
                     ptBR: "Aguardando na fila", ru: "Ожидает в очереди", zh: "正在队列中等待")
    }
    func queuedCount(_ count: Int) -> String {
        BotL10n.text(locale, en: count == 1 ? "1 queued message" : "\(count) queued messages",
                     de: "Wartende Nachrichten: \(count)", es: "Mensajes en cola: \(count)",
                     fr: "Messages en file d’attente : \(count)", ja: "キュー内のメッセージ: \(count)",
                     ko: "대기 중인 메시지 \(count)개", ptBR: "Mensagens na fila: \(count)",
                     ru: "Сообщений в очереди: \(count)", zh: "排队消息：\(count)")
    }
    var steerNow: String {
        BotL10n.text(locale, en: "Steer now", de: "Jetzt einfließen lassen", es: "Aplicar ahora", fr: "Appliquer maintenant",
                     ja: "今すぐ反映", ko: "지금 반영", ptBR: "Aplicar agora", ru: "Учесть сейчас", zh: "立即介入")
    }
    var edit: String {
        BotL10n.text(locale, en: "Edit", de: "Bearbeiten", es: "Editar", fr: "Modifier",
                     ja: "編集", ko: "편집", ptBR: "Editar", ru: "Изменить", zh: "编辑")
    }
    var cancelQueued: String {
        BotL10n.text(locale, en: "Cancel queued message", de: "Wartende Nachricht abbrechen",
                     es: "Cancelar mensaje en cola", fr: "Annuler le message en file d’attente",
                     ja: "キュー内のメッセージをキャンセル", ko: "대기 중인 메시지 취소", ptBR: "Cancelar mensagem na fila",
                     ru: "Отменить сообщение в очереди", zh: "取消排队消息")
    }
    var showQueued: String {
        BotL10n.text(locale, en: "Shows the queued messages", de: "Zeigt die wartenden Nachrichten an",
                     es: "Muestra los mensajes en cola", fr: "Affiche les messages en file d’attente",
                     ja: "キュー内のメッセージを表示します", ko: "대기 중인 메시지를 펼쳐요",
                     ptBR: "Mostra as mensagens na fila", ru: "Показывает сообщения в очереди", zh: "展开排队消息")
    }
    var hideQueued: String {
        BotL10n.text(locale, en: "Hides the queued messages", de: "Blendet die wartenden Nachrichten aus",
                     es: "Oculta los mensajes en cola", fr: "Masque les messages en file d’attente",
                     ja: "キュー内のメッセージを隠します", ko: "대기 중인 메시지를 접어요",
                     ptBR: "Oculta as mensagens na fila", ru: "Скрывает сообщения в очереди", zh: "收起排队消息")
    }
    var waitsForComputer: String {
        BotL10n.text(locale, en: "Sends when back online", de: "Wird gesendet, sobald wieder online",
                     es: "Se enviará al recuperar la conexión", fr: "Envoi au retour de la connexion",
                     ja: "オンラインに戻ると送信されます", ko: "다시 연결되면 보내요", ptBR: "Envia quando voltar a ficar online",
                     ru: "Отправится после восстановления связи", zh: "恢复在线后发送")
    }
    var couldNotKeepMessage: String {
        BotL10n.text(locale, en: "Could not save the message", de: "Nachricht konnte nicht gespeichert werden",
                     es: "No se pudo guardar el mensaje", fr: "Impossible d’enregistrer le message",
                     ja: "メッセージを保存できませんでした", ko: "메시지를 저장하지 못했어요",
                     ptBR: "Não foi possível salvar a mensagem", ru: "Не удалось сохранить сообщение", zh: "无法保存消息")
    }
    var steer: String {
        BotL10n.text(locale, en: "Steer", de: "Einfließen lassen", es: "Aplicar ya", fr: "Appliquer",
                     ja: "すぐ反映", ko: "바로 반영", ptBR: "Aplicar já", ru: "Учесть сразу", zh: "介入")
    }
    var steerDetail: String {
        BotL10n.text(locale, en: "Joins the running turn", de: "Fließt in den laufenden Durchgang ein",
                     es: "Se suma al turno en curso", fr: "S’ajoute au tour en cours", ja: "実行中の処理に反映します",
                     ko: "진행 중인 작업에 반영해요", ptBR: "Entra no turno em andamento", ru: "Добавится к текущему ходу",
                     zh: "加入正在进行的回合")
    }
    var queue: String {
        BotL10n.text(locale, en: "Queue", de: "Einreihen", es: "Encolar", fr: "Mettre en file",
                     ja: "キューに追加", ko: "대기열에 추가", ptBR: "Enfileirar", ru: "В очередь", zh: "排队")
    }
    var queueDetail: String {
        BotL10n.text(locale, en: "Starts after the running turn", de: "Startet nach dem laufenden Durchgang",
                     es: "Empieza después del turno en curso", fr: "Démarre après le tour en cours",
                     ja: "実行中の処理の後に開始します", ko: "진행 중인 작업이 끝나면 시작해요",
                     ptBR: "Começa depois do turno em andamento", ru: "Начнётся после текущего хода", zh: "当前回合结束后开始")
    }
    var sendMessage: String {
        BotL10n.text(locale, en: "Send message", de: "Nachricht senden", es: "Enviar mensaje", fr: "Envoyer le message",
                     ja: "メッセージを送信", ko: "메시지 보내기", ptBR: "Enviar mensagem", ru: "Отправить сообщение",
                     zh: "发送消息")
    }
    var chooseHowToSend: String {
        BotL10n.text(locale, en: "Hold to choose how to send this message",
                     de: "Gedrückt halten, um die Sendeart zu wählen", es: "Mantén pulsado para elegir cómo enviar el mensaje",
                     fr: "Maintenez pour choisir comment envoyer ce message", ja: "長押しして送信方法を選択",
                     ko: "길게 눌러 보내는 방법을 선택하세요", ptBR: "Toque e segure para escolher como enviar a mensagem",
                     ru: "Удерживайте, чтобы выбрать способ отправки", zh: "长按选择发送方式")
    }
    var stopping: String {
        BotL10n.text(locale, en: "Stopping…", de: "Wird gestoppt…", es: "Deteniendo…", fr: "Arrêt…",
                     ja: "停止中…", ko: "중지하는 중…", ptBR: "Parando…", ru: "Остановка…", zh: "正在停止…")
    }
    var notResponding: String {
        BotL10n.text(locale, en: "The agent is not responding to Stop.", de: "Der Agent reagiert nicht auf „Stopp“.",
                     es: "El agente no responde a la orden de detener.", fr: "L’agent ne répond pas à la demande d’arrêt.",
                     ja: "エージェントが停止の要求に応答しません。", ko: "에이전트가 중지 요청에 응답하지 않아요.",
                     ptBR: "O agente não está respondendo ao pedido de parar.", ru: "Агент не реагирует на остановку.",
                     zh: "代理未响应停止请求。")
    }
    var stopAgain: String {
        BotL10n.text(locale, en: "Stop again", de: "Erneut stoppen", es: "Detener de nuevo", fr: "Arrêter à nouveau",
                     ja: "もう一度停止", ko: "다시 중지", ptBR: "Parar novamente", ru: "Остановить ещё раз", zh: "再次停止")
    }
    var queueFailed: String {
        BotL10n.text(locale, en: "Could not send the queued message",
                     de: "Wartende Nachricht konnte nicht gesendet werden", es: "No se pudo enviar el mensaje en cola",
                     fr: "Impossible d’envoyer le message en file d’attente", ja: "キュー内のメッセージを送信できませんでした",
                     ko: "대기 중인 메시지를 보내지 못했습니다", ptBR: "Não foi possível enviar a mensagem na fila",
                     ru: "Не удалось отправить сообщение из очереди", zh: "无法发送排队消息")
    }
    var sendNow: String {
        BotL10n.text(locale, en: "Send now", de: "Jetzt senden", es: "Enviar ahora", fr: "Envoyer maintenant",
                     ja: "今すぐ送信", ko: "지금 보내기", ptBR: "Enviar agora", ru: "Отправить сейчас", zh: "立即发送")
    }
    var sendNowLabel: String {
        BotL10n.text(locale,
                     en: "Send now. The queue resumes from the first message",
                     de: "Jetzt senden. Die Warteschlange wird ab der ersten Nachricht fortgesetzt",
                     es: "Enviar ahora. La cola se reanuda desde el primer mensaje",
                     fr: "Envoyer maintenant. La file reprend à partir du premier message",
                     ja: "今すぐ送信。キューは最初のメッセージから再開します",
                     ko: "지금 보내기. 첫 메시지부터 대기열이 다시 시작됩니다",
                     ptBR: "Enviar agora. A fila é retomada a partir da primeira mensagem",
                     ru: "Отправить сейчас. Очередь возобновится с первого сообщения",
                     zh: "立即发送。队列将从第一条消息继续")
    }

    // MARK: Status lines (diagnosticMessages.ts)

    func homeOffline(_ computer: String) -> String {
        BotL10n.text(locale,
                     en: "Home machine is offline (\(computer))",
                     de: "Home-Computer ist offline (\(computer))",
                     es: "El equipo sede está sin conexión (\(computer))",
                     fr: "L’ordinateur d’attache est hors ligne (\(computer))",
                     ja: "ホームコンピューターはオフラインです（\(computer)）",
                     ko: "홈 컴퓨터가 오프라인입니다 (\(computer))",
                     ptBR: "O computador de origem está offline (\(computer))",
                     ru: "Домашний компьютер не в сети (\(computer))",
                     zh: "主机电脑已离线（\(computer)）")
    }
    func moveHome(_ computer: String) -> String {
        BotL10n.text(locale,
                     en: "Make \(computer) the home",
                     de: "\(computer) als Home festlegen",
                     es: "Usar \(computer) como sede",
                     fr: "Définir \(computer) comme ordinateur d’attache",
                     ja: "\(computer) をホームにする",
                     ko: "\(computer)을(를) 홈으로 설정",
                     ptBR: "Definir \(computer) como origem",
                     ru: "Сделать \(computer) домашним",
                     zh: "将 \(computer) 设为主机")
    }
    func homeMovedNotListed(_ computer: String) -> String {
        BotL10n.text(locale,
                     en: "\(computer) is now the home. Its bot is not ready yet, so open it again in a moment.",
                     de: "\(computer) ist jetzt das Home. Der Bot dort ist noch nicht bereit, also gleich noch einmal öffnen.",
                     es: "\(computer) es ahora la sede. Su bot aún no está listo, así que ábrelo de nuevo en un momento.",
                     fr: "\(computer) est désormais l’ordinateur d’attache. Son bot n’est pas encore prêt, rouvrez-le dans un instant.",
                     ja: "\(computer) がホームになりました。ボットの準備がまだできていないため、少ししてからもう一度開いてください。",
                     ko: "\(computer)이(가) 이제 홈입니다. 봇이 아직 준비되지 않았으니 잠시 후 다시 여세요.",
                     ptBR: "\(computer) agora é a origem. O bot dele ainda não está pronto, então abra novamente em instantes.",
                     ru: "Теперь домашний компьютер — \(computer). Его бот ещё не готов, поэтому откройте его снова чуть позже.",
                     zh: "\(computer) 现在是主机。它的机器人尚未就绪，请稍后重新打开。")
    }
    func modelUnavailable(_ model: String) -> String {
        BotL10n.text(locale, en: "Model unavailable: \(model)", de: "Modell nicht verfügbar: \(model)",
                     es: "Modelo no disponible: \(model)", fr: "Modèle indisponible : \(model)",
                     ja: "モデルを利用できません: \(model)", ko: "사용할 수 없는 모델: \(model)",
                     ptBR: "Modelo indisponível: \(model)", ru: "Модель недоступна: \(model)", zh: "模型不可用：\(model)")
    }
    func waiting(approvals: Int, answers: Int) -> String {
        var parts: [String] = []
        if approvals > 0 {
            parts.append(BotL10n.text(locale, en: "\(approvals) waiting for your approval",
                                      de: "Wartet auf Genehmigung: \(approvals)", es: "Pendientes de tu aprobación: \(approvals)",
                                      fr: "En attente de votre approbation : \(approvals)", ja: "承認待ち: \(approvals)",
                                      ko: "승인 대기 \(approvals)건", ptBR: "Aguardando sua aprovação: \(approvals)",
                                      ru: "Ждут вашего одобрения: \(approvals)", zh: "等待你批准：\(approvals)"))
        }
        if answers > 0 {
            parts.append(BotL10n.text(locale, en: "\(answers) waiting for your answer",
                                      de: "Wartet auf Antwort: \(answers)", es: "Pendientes de tu respuesta: \(answers)",
                                      fr: "En attente de votre réponse : \(answers)", ja: "回答待ち: \(answers)",
                                      ko: "답변 대기 \(answers)건", ptBR: "Aguardando sua resposta: \(answers)",
                                      ru: "Ждут вашего ответа: \(answers)", zh: "等待你回答：\(answers)"))
        }
        return parts.joined(separator: " · ")
    }
    var openChat: String {
        BotL10n.text(locale, en: "Open the chat", de: "Chat öffnen", es: "Abrir el chat", fr: "Ouvrir le chat",
                     ja: "チャットを開く", ko: "채팅 열기", ptBR: "Abrir o chat", ru: "Открыть чат", zh: "打开聊天")
    }
    var answer: String {
        BotL10n.text(locale, en: "Answer", de: "Antworten", es: "Responder", fr: "Répondre",
                     ja: "回答する", ko: "답변하기", ptBR: "Responder", ru: "Ответить", zh: "回答")
    }

    // MARK: html.render pages

    var pageFailed: String {
        BotL10n.text(locale, en: "Could not load HTML render.", de: "HTML-Darstellung konnte nicht geladen werden.",
                     es: "No se pudo cargar la vista HTML.", fr: "Impossible de charger le rendu HTML.",
                     ja: "HTML の表示を読み込めませんでした。", ko: "HTML 페이지를 불러오지 못했습니다.",
                     ptBR: "Não foi possível carregar a renderização HTML.", ru: "Не удалось загрузить HTML-страницу.",
                     zh: "无法加载 HTML 渲染内容。")
    }
}
