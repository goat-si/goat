import Foundation

/// Copy of the composer, the feed and the question cards. Question card English stays in GoatBotQuestionCopy.
extension BotL10n {
    static func sentAt(_ time: String, _ l: Locale) -> String {
        text(
            l,
            en: "Sent at \(time)",
            de: "Gesendet um \(time)",
            es: "Enviado a las \(time)",
            fr: "Envoyé à \(time)",
            ja: "\(time)に送信",
            ko: "\(time)에 보냄",
            ptBR: "Enviado às \(time)",
            ru: "Отправлено в \(time)",
            zh: "发送于 \(time)"
        )
    }

    static func stopAndSend(_ l: Locale) -> String {
        text(
            l,
            en: "Stop and send",
            de: "Stoppen und senden",
            es: "Detener y enviar",
            fr: "Arrêter et envoyer",
            ja: "停止して送信",
            ko: "중지하고 보내기",
            ptBR: "Parar e enviar",
            ru: "Остановить и отправить",
            zh: "停止并发送"
        )
    }

    static func openLiveVoice(_ l: Locale) -> String {
        text(
            l,
            en: "Open live voice",
            de: "Live-Sprache öffnen",
            es: "Abrir voz en vivo",
            fr: "Ouvrir la voix en direct",
            ja: "ライブ音声を開く",
            ko: "라이브 음성 열기",
            ptBR: "Abrir voz ao vivo",
            ru: "Открыть голосовой режим",
            zh: "打开实时语音"
        )
    }

    static func startLiveVoice(_ l: Locale) -> String {
        text(
            l,
            en: "Start live voice",
            de: "Live-Sprache starten",
            es: "Iniciar voz en vivo",
            fr: "Démarrer la voix en direct",
            ja: "ライブ音声を開始",
            ko: "라이브 음성 시작",
            ptBR: "Iniciar voz ao vivo",
            ru: "Начать голосовой режим",
            zh: "开始实时语音"
        )
    }

    static func chooseModel(_ l: Locale) -> String {
        text(
            l,
            en: "Choose model",
            de: "Modell auswählen",
            es: "Elegir modelo",
            fr: "Choisir un modèle",
            ja: "モデルを選択",
            ko: "모델 선택",
            ptBR: "Escolher modelo",
            ru: "Выбрать модель",
            zh: "选择模型"
        )
    }

    static func chooseModelCurrent(_ model: String, _ l: Locale) -> String {
        text(
            l,
            en: "Choose model, \(model)",
            de: "Modell auswählen, \(model)",
            es: "Elegir modelo, \(model)",
            fr: "Choisir un modèle, \(model)",
            ja: "モデルを選択、\(model)",
            ko: "모델 선택, \(model)",
            ptBR: "Escolher modelo, \(model)",
            ru: "Выбрать модель, \(model)",
            zh: "选择模型，\(model)"
        )
    }

    static func choosesModel(_ l: Locale) -> String {
        text(
            l,
            en: "Chooses the model",
            de: "Wählt das Modell aus",
            es: "Elige el modelo",
            fr: "Choisit le modèle",
            ja: "モデルを選びます",
            ko: "모델을 선택해요",
            ptBR: "Escolhe o modelo",
            ru: "Выбор модели",
            zh: "用于选择模型"
        )
    }

    static func failedToRead(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Failed to read '\(name)'.",
            de: "„\(name)“ konnte nicht gelesen werden.",
            es: "No se pudo leer «\(name)».",
            fr: "Impossible de lire « \(name) ».",
            ja: "「\(name)」を読み込めませんでした。",
            ko: "'\(name)' 파일을 읽지 못했어요.",
            ptBR: "Não foi possível ler '\(name)'.",
            ru: "Не удалось прочитать «\(name)».",
            zh: "无法读取“\(name)”。"
        )
    }

    static func questionBadge(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.badgeQuestion,
            de: "Frage",
            es: "Pregunta",
            fr: "Question",
            ja: "質問",
            ko: "질문",
            ptBR: "Pergunta",
            ru: "Вопрос",
            zh: "问题"
        )
    }

    static func decisionBadge(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.badgeDecision,
            de: "Entscheidung nötig",
            es: "Se necesita una decisión",
            fr: "Décision requise",
            ja: "判断が必要",
            ko: "결정 필요",
            ptBR: "Decisão necessária",
            ru: "Нужно решение",
            zh: "需要决定"
        )
    }

    static func somethingElse(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.somethingElse,
            de: "Etwas anderes",
            es: "Otra cosa",
            fr: "Autre chose",
            ja: "その他",
            ko: "직접 입력",
            ptBR: "Outra opção",
            ru: "Другое",
            zh: "其他"
        )
    }

    static func somethingElseHint(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.somethingElseHint,
            de: "Eigene Antwort eingeben",
            es: "Escribe tu propia respuesta",
            fr: "Saisissez votre réponse",
            ja: "自分で回答を入力",
            ko: "원하는 답변을 입력해요",
            ptBR: "Digite sua própria resposta",
            ru: "Введите свой ответ",
            zh: "输入你自己的回答"
        )
    }

    static func customAnswerPlaceholder(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.customAnswerPlaceholder,
            de: "Eigene Antwort eingeben…",
            es: "Escribe tu respuesta…",
            fr: "Saisissez votre réponse…",
            ja: "回答を入力…",
            ko: "답변을 입력해 주세요…",
            ptBR: "Digite sua resposta…",
            ru: "Введите свой ответ…",
            zh: "输入你的回答…"
        )
    }

    static func submitAnswer(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.submitSingle,
            de: "Antwort senden",
            es: "Enviar respuesta",
            fr: "Envoyer la réponse",
            ja: "回答を送信",
            ko: "답변 보내기",
            ptBR: "Enviar resposta",
            ru: "Отправить ответ",
            zh: "提交回答"
        )
    }

    static func submitAnswers(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.submitMultiple,
            de: "Antworten senden",
            es: "Enviar respuestas",
            fr: "Envoyer les réponses",
            ja: "回答を送信",
            ko: "답변 모두 보내기",
            ptBR: "Enviar respostas",
            ru: "Отправить ответы",
            zh: "提交全部回答"
        )
    }

    static func dismissWithoutAnswering(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.dismissWithoutAnswering,
            de: "Ohne Antwort schließen",
            es: "Descartar sin responder",
            fr: "Fermer sans répondre",
            ja: "回答せずに閉じる",
            ko: "답변 없이 닫기",
            ptBR: "Dispensar sem responder",
            ru: "Закрыть без ответа",
            zh: "不回答并关闭"
        )
    }

    static func cannotAnswer(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.cannotOperate,
            de: "Diese Verbindung kann keine Fragen beantworten.",
            es: "Esta conexión no puede responder preguntas.",
            fr: "Cette connexion ne permet pas de répondre aux questions.",
            ja: "この接続では質問に回答できません。",
            ko: "이 연결에서는 질문에 답할 수 없어요.",
            ptBR: "Esta conexão não pode responder perguntas.",
            ru: "Это подключение не позволяет отвечать на вопросы.",
            zh: "此连接无法回答问题。"
        )
    }

    static func notResumable(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.notResumable,
            de: "Der Anbieterprozess für diese Anfrage ist nicht mehr verfügbar. Unterbrich den Lauf oder starte ihn neu, um fortzufahren.",
            es: "El proceso del proveedor de esta solicitud ya no está disponible. Interrumpe o reinicia la ejecución para continuar.",
            fr: "Le processus fournisseur de cette demande n’est plus disponible. Interrompez ou relancez l’exécution pour continuer.",
            ja: "このリクエストのプロバイダープロセスは利用できなくなりました。続けるには実行を中断するか再起動してください。",
            ko: "이 요청을 처리하던 제공자 프로세스를 더 이상 사용할 수 없어요. 계속하려면 실행을 중단하거나 다시 시작해 주세요.",
            ptBR: "O processo do provedor desta solicitação não está mais disponível. Interrompa ou reinicie a execução para continuar.",
            ru: "Процесс провайдера для этого запроса больше недоступен. Прервите или перезапустите выполнение, чтобы продолжить.",
            zh: "处理此请求的提供方进程已不可用。请中断或重新启动运行后继续。"
        )
    }

    static func requestClosedTitle(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.closedTitle,
            de: "Diese Anfrage ist nicht mehr offen",
            es: "Esta solicitud ya no está abierta",
            fr: "Cette demande n’est plus ouverte",
            ja: "このリクエストは終了しました",
            ko: "이미 종료된 요청이에요",
            ptBR: "Esta solicitação não está mais aberta",
            ru: "Этот запрос уже закрыт",
            zh: "此请求已关闭"
        )
    }

    static func requestClosedDetail(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.closedDetail,
            de: "Vielleicht hat ein anderes Gerät geantwortet oder der Agent hat sie geschlossen. Hier ist nichts mehr zu tun.",
            es: "Puede que otro dispositivo haya respondido o que el agente la haya cerrado. No hay nada más que hacer aquí.",
            fr: "Un autre appareil y a peut-être répondu, ou l’agent l’a fermée. Il n’y a plus rien à faire ici.",
            ja: "別のデバイスで回答されたか、エージェントが終了した可能性があります。ここで行う操作はありません。",
            ko: "다른 기기에서 답했거나 에이전트가 요청을 닫았을 수 있어요. 여기에서 더 할 일은 없어요.",
            ptBR: "Outro dispositivo pode ter respondido, ou o agente a encerrou. Não há mais nada a fazer aqui.",
            ru: "Возможно, на него ответили с другого устройства или агент его закрыл. Здесь больше ничего не нужно делать.",
            zh: "可能已在其他设备上回答，或被代理关闭。此处无需其他操作。"
        )
    }

    static func sendingAnswer(_ l: Locale) -> String {
        text(
            l,
            en: GoatBotQuestionCopy.waiting,
            de: "Antwort wird gesendet…",
            es: "Enviando respuesta…",
            fr: "Envoi de la réponse…",
            ja: "回答を送信中…",
            ko: "답변을 보내는 중…",
            ptBR: "Enviando resposta…",
            ru: "Отправка ответа…",
            zh: "正在发送回答…"
        )
    }

    static func checked(_ l: Locale) -> String {
        text(
            l,
            en: "checked",
            de: "ausgewählt",
            es: "marcado",
            fr: "coché",
            ja: "選択中",
            ko: "선택됨",
            ptBR: "marcado",
            ru: "отмечено",
            zh: "已选中"
        )
    }

    static func unchecked(_ l: Locale) -> String {
        text(
            l,
            en: "unchecked",
            de: "nicht ausgewählt",
            es: "sin marcar",
            fr: "non coché",
            ja: "未選択",
            ko: "선택 안 됨",
            ptBR: "desmarcado",
            ru: "не отмечено",
            zh: "未选中"
        )
    }

    static func typeAnswerInMessageField(_ l: Locale) -> String {
        text(
            l,
            en: "Type your own answer in the message field",
            de: "Gib deine Antwort im Nachrichtenfeld ein",
            es: "Escribe tu respuesta en el campo de mensaje",
            fr: "Saisissez votre réponse dans le champ de message",
            ja: "メッセージ欄に回答を入力します",
            ko: "메시지 입력란에 답변을 입력해요",
            ptBR: "Digite sua resposta no campo de mensagem",
            ru: "Введите ответ в поле сообщения",
            zh: "在消息框中输入你的回答"
        )
    }

    /// "Open {name}" for attachments and artifacts.
    static func openItem(_ name: String, _ l: Locale) -> String {
        openBot(name, l)
    }
}
