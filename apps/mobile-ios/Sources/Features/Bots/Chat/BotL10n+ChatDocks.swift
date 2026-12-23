import Foundation

/// Unread markers, stalled work, deferred switch, typed approval and composer suggestion copy.
extension BotL10n {
    static func chatUnreadDivider(_ l: Locale) -> String {
        text(
            l, en: "New", de: "Neu", es: "Nuevo", fr: "Nouveau", ja: "新着", ko: "새 메시지", ptBR: "Novas", ru: "Новые",
            zh: "新消息"
        )
    }

    static func chatUnreadDividerLabel(_ l: Locale) -> String {
        text(
            l, en: "New messages", de: "Neue Nachrichten", es: "Mensajes nuevos", fr: "Nouveaux messages", ja: "新しいメッセージ",
            ko: "새 메시지", ptBR: "Novas mensagens", ru: "Новые сообщения", zh: "新消息"
        )
    }

    static func chatUnreadHide(_ l: Locale) -> String {
        text(
            l, en: "Hide new messages", de: "Neue Nachrichten ausblenden", es: "Ocultar mensajes nuevos",
            fr: "Masquer les nouveaux messages", ja: "新しいメッセージの表示を消す", ko: "새 메시지 알림 숨기기", ptBR: "Ocultar novas mensagens",
            ru: "Скрыть новые сообщения", zh: "隐藏新消息提示"
        )
    }

    static func chatUnreadCount(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "\(count) new message\(count == 1 ? "" : "s")", de: "Neue Nachrichten: \(count)",
            es: "Mensajes nuevos: \(count)", fr: "Nouveaux messages : \(count)", ja: "新しいメッセージ: \(count)",
            ko: "새 메시지 \(count)개", ptBR: "Novas mensagens: \(count)", ru: "Новые сообщения: \(count)", zh: "新消息：\(count)"
        )
    }

    static func chatUnreadJumpFirst(_ messages: String, _ l: Locale) -> String {
        text(
            l, en: "\(messages), scrolls to the first", de: "\(messages), springt zur ersten",
            es: "\(messages), ir al primero", fr: "\(messages), aller au premier", ja: "\(messages)、最初のメッセージへ移動",
            ko: "\(messages), 첫 메시지로 이동", ptBR: "\(messages), ir para a primeira", ru: "\(messages), перейти к первому",
            zh: "\(messages)，滚动到第一条"
        )
    }

    static func chatUnreadJumpNewest(_ messages: String, _ l: Locale) -> String {
        text(
            l, en: "\(messages), scrolls to the newest", de: "\(messages), springt zur neuesten",
            es: "\(messages), ir al más reciente", fr: "\(messages), aller au plus récent", ja: "\(messages)、最新のメッセージへ移動",
            ko: "\(messages), 최신 메시지로 이동", ptBR: "\(messages), ir para a mais recente",
            ru: "\(messages), перейти к последнему", zh: "\(messages)，滚动到最新一条"
        )
    }

    static func chatWorkLoadFailed(_ l: Locale) -> String {
        text(
            l, en: "Could not load bot work.", de: "Die Aufgaben des Bots konnten nicht geladen werden.",
            es: "No se pudo cargar el trabajo del bot.", fr: "Impossible de charger les tâches du bot.",
            ja: "ボットの作業を読み込めませんでした。", ko: "봇의 작업을 불러오지 못했습니다.", ptBR: "Não foi possível carregar o trabalho do bot.",
            ru: "Не удалось загрузить задачи бота.", zh: "无法加载机器人的工作。"
        )
    }

    static func chatStallUpdateFailed(_ l: Locale) -> String {
        text(
            l, en: "Could not update stalled work.", de: "Die hängende Aufgabe konnte nicht aktualisiert werden.",
            es: "No se pudo actualizar el trabajo detenido.", fr: "Impossible de mettre à jour la tâche bloquée.",
            ja: "停滞している作業を更新できませんでした。", ko: "멈춘 작업을 업데이트하지 못했습니다.", ptBR: "Não foi possível atualizar o trabalho parado.",
            ru: "Не удалось обновить зависшую задачу.", zh: "无法更新停滞的工作。"
        )
    }

    static func chatStallLine(_ title: String, _ time: String, _ l: Locale) -> String {
        text(
            l, en: "“\(title)”: no progress since \(time)", de: "„\(title)“: kein Fortschritt seit \(time)",
            es: "«\(title)»: sin avances desde \(time)", fr: "« \(title) » : aucune progression depuis \(time)",
            ja: "「\(title)」: \(time) から進捗がありません", ko: "“\(title)”: \(time) 이후 진행 없음",
            ptBR: "“\(title)”: sem progresso desde \(time)", ru: "«\(title)»: нет прогресса с \(time)",
            zh: "“\(title)”：自 \(time) 起没有进展"
        )
    }

    static func chatStallLabel(_ l: Locale) -> String {
        text(
            l, en: "Stalled work", de: "Hängende Aufgaben", es: "Trabajo detenido", fr: "Tâches bloquées", ja: "停滞している作業",
            ko: "멈춘 작업", ptBR: "Trabalho parado", ru: "Зависшие задачи", zh: "停滞的工作"
        )
    }

    static func chatStallStop(_ l: Locale) -> String {
        text(
            l, en: "Stop", de: "Stoppen", es: "Detener", fr: "Arrêter", ja: "停止", ko: "중지", ptBR: "Parar", ru: "Остановить",
            zh: "停止"
        )
    }

    static func chatStallWait(_ l: Locale) -> String {
        text(
            l, en: "Keep waiting", de: "Weiter warten", es: "Seguir esperando", fr: "Continuer d’attendre", ja: "待機を続ける",
            ko: "계속 기다리기", ptBR: "Continuar aguardando", ru: "Подождать ещё", zh: "继续等待"
        )
    }

    static func chatStallOpenTask(_ l: Locale) -> String {
        text(
            l, en: "Open task", de: "Aufgabe öffnen", es: "Abrir tarea", fr: "Ouvrir la tâche", ja: "タスクを開く", ko: "작업 열기",
            ptBR: "Abrir tarefa", ru: "Открыть задачу", zh: "打开任务"
        )
    }

    static func chatSwitchStatus(_ provider: String, _ l: Locale) -> String {
        text(
            l, en: "Switching to \(provider) next turn", de: "Wechsel zu \(provider) im nächsten Durchgang",
            es: "Cambio a \(provider) en el próximo turno", fr: "Passage à \(provider) au prochain tour",
            ja: "次のターンで \(provider) に切り替えます", ko: "다음 턴에 \(provider)(으)로 전환",
            ptBR: "Mudança para \(provider) no próximo turno", ru: "Переход на \(provider) со следующего хода",
            zh: "下一回合切换到 \(provider)"
        )
    }

    static func chatSwitchNow(_ l: Locale) -> String {
        text(
            l, en: "Switch now", de: "Jetzt wechseln", es: "Cambiar ahora", fr: "Changer maintenant", ja: "今すぐ切り替え",
            ko: "지금 전환", ptBR: "Trocar agora", ru: "Переключить сейчас", zh: "立即切换"
        )
    }

    static func chatSwitchNowHint(_ provider: String, _ l: Locale) -> String {
        text(
            l, en: "Stop the current turn and switch to \(provider) now",
            de: "Aktuellen Durchgang stoppen und jetzt zu \(provider) wechseln",
            es: "Detener el turno actual y cambiar a \(provider) ahora",
            fr: "Arrêter le tour en cours et passer à \(provider) maintenant", ja: "現在のターンを停止して今すぐ \(provider) に切り替える",
            ko: "현재 턴을 중지하고 지금 \(provider)(으)로 전환", ptBR: "Parar o turno atual e mudar para \(provider) agora",
            ru: "Остановить текущий ход и сейчас переключиться на \(provider)", zh: "停止当前回合并立即切换到 \(provider)"
        )
    }

    /// The typed words are parsed, so languages the parser does not know keep yes and no.
    static func chatApprovalHint(_ l: Locale) -> String {
        text(
            l, en: "You can also reply “yes” or “no”.", de: "Du kannst auch mit „yes“ oder „no“ antworten.",
            es: "También puedes responder «yes» o «no».", fr: "Vous pouvez aussi répondre « yes » ou « no ».",
            ja: "「yes」または「no」と返信することもできます。", ko: "“승인” 또는 “거절”이라고 답해도 됩니다.",
            ptBR: "Você também pode responder “yes” ou “no”.", ru: "Можно также ответить «yes» или «no».",
            zh: "也可以直接回复“yes”或“no”。"
        )
    }

    static func chatApprovalCardChanged(_ l: Locale) -> String {
        text(
            l, en: "Approval card changed; tap the card to review.",
            de: "Die Genehmigungskarte hat sich geändert. Zum Prüfen auf die Karte tippen.",
            es: "La tarjeta de aprobación cambió. Tócala para revisarla.",
            fr: "La carte d’approbation a changé. Touchez-la pour la vérifier.", ja: "承認カードが変わりました。カードをタップして確認してください。",
            ko: "승인 카드가 바뀌었습니다. 카드를 눌러 확인하세요.", ptBR: "O cartão de aprovação mudou. Toque nele para revisar.",
            ru: "Карточка одобрения изменилась. Нажмите на неё, чтобы проверить.", zh: "审批卡片已更改，请点按卡片查看。"
        )
    }

    static func chatSuggestionBot(_ l: Locale) -> String {
        text(
            l, en: "Bot", de: "Bot", es: "Bot", fr: "Bot", ja: "ボット", ko: "봇", ptBR: "Bot", ru: "Бот", zh: "机器人"
        )
    }

    static func chatSuggestionMachine(_ l: Locale) -> String {
        text(
            l, en: "Machine", de: "Computer", es: "Equipo", fr: "Ordinateur", ja: "コンピューター", ko: "컴퓨터", ptBR: "Computador",
            ru: "Компьютер", zh: "电脑"
        )
    }

    static func chatSuggestionThread(_ l: Locale) -> String {
        text(
            l, en: "Thread", de: "Thread", es: "Hilo", fr: "Conversation", ja: "スレッド", ko: "스레드", ptBR: "Conversa",
            ru: "Тред", zh: "线程"
        )
    }

    static func chatSuggestionThreadOn(_ machine: String, _ l: Locale) -> String {
        text(
            l, en: "Thread · \(machine)", de: "Thread · \(machine)", es: "Hilo · \(machine)",
            fr: "Conversation · \(machine)", ja: "スレッド · \(machine)", ko: "스레드 · \(machine)", ptBR: "Conversa · \(machine)",
            ru: "Тред · \(machine)", zh: "线程 · \(machine)"
        )
    }

    static func chatCommandClear(_ l: Locale) -> String {
        text(
            l, en: "Clear context and start a fresh session", de: "Kontext leeren und neue Sitzung starten",
            es: "Borrar el contexto e iniciar una sesión nueva", fr: "Effacer le contexte et démarrer une nouvelle session",
            ja: "コンテキストを消去して新しいセッションを開始", ko: "맥락을 지우고 새 세션 시작", ptBR: "Limpar o contexto e iniciar uma nova sessão",
            ru: "Очистить контекст и начать новый сеанс", zh: "清除上下文并开始新会话"
        )
    }

    static func chatCommandModel(_ l: Locale) -> String {
        text(
            l, en: "Switch the bot's model", de: "Modell des Bots wechseln", es: "Cambiar el modelo del bot",
            fr: "Changer le modèle du bot", ja: "ボットのモデルを切り替える", ko: "봇의 모델 변경", ptBR: "Trocar o modelo do bot",
            ru: "Сменить модель бота", zh: "切换机器人的模型"
        )
    }
}
