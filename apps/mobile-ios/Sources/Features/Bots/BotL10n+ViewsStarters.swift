import Foundation

/// Copy of the empty bot chat and its starter prompts.
extension BotL10n {
    static func starterResearch(_ l: Locale) -> String {
        text(
            l,
            en: "Research & summarize",
            de: "Recherchieren & zusammenfassen",
            es: "Investigar y resumir",
            fr: "Rechercher et résumer",
            ja: "調査して要約",
            ko: "조사하고 요약하기",
            ptBR: "Pesquisar e resumir",
            ru: "Изучить и обобщить",
            zh: "调研并总结"
        )
    }

    static func starterPlanDraft(_ l: Locale) -> String {
        text(
            l,
            en: "Plan & draft",
            de: "Planen & entwerfen",
            es: "Planificar y redactar",
            fr: "Planifier et rédiger",
            ja: "計画と下書き",
            ko: "계획하고 초안 쓰기",
            ptBR: "Planejar e redigir",
            ru: "Спланировать и написать",
            zh: "规划并起草"
        )
    }

    static func starterRoutine(_ l: Locale) -> String {
        text(
            l,
            en: "Set up a routine",
            de: "Routine einrichten",
            es: "Crear una rutina",
            fr: "Créer une routine",
            ja: "ルーティンを設定",
            ko: "루틴 설정하기",
            ptBR: "Criar uma rotina",
            ru: "Настроить сценарий",
            zh: "设置例行任务"
        )
    }

    static func starterCoding(_ l: Locale) -> String {
        text(
            l,
            en: "Start a coding task",
            de: "Programmieraufgabe starten",
            es: "Iniciar tarea de código",
            fr: "Lancer une tâche de code",
            ja: "コーディングを開始",
            ko: "코딩 작업 시작",
            ptBR: "Iniciar tarefa de código",
            ru: "Начать задачу по коду",
            zh: "开始编程任务"
        )
    }

    static func starterStatus(_ l: Locale) -> String {
        text(
            l,
            en: "Check status",
            de: "Status prüfen",
            es: "Consultar el estado",
            fr: "Voir l’état",
            ja: "状況を確認",
            ko: "상태 확인",
            ptBR: "Ver o status",
            ru: "Проверить статус",
            zh: "查看状态"
        )
    }

    static func starterNextSteps(_ l: Locale) -> String {
        text(
            l,
            en: "Plan next steps",
            de: "Nächste Schritte planen",
            es: "Planificar próximos pasos",
            fr: "Planifier la suite",
            ja: "次の手順を計画",
            ko: "다음 단계 계획",
            ptBR: "Planejar próximos passos",
            ru: "Спланировать шаги",
            zh: "规划下一步"
        )
    }

    static func starterRunCoding(_ l: Locale) -> String {
        text(
            l,
            en: "Run a coding task",
            de: "Programmieraufgabe ausführen",
            es: "Ejecutar tarea de código",
            fr: "Exécuter une tâche de code",
            ja: "コーディングを実行",
            ko: "코딩 작업 실행",
            ptBR: "Executar tarefa de código",
            ru: "Выполнить задачу по коду",
            zh: "执行编程任务"
        )
    }

    static func draftResearch(_ l: Locale) -> String {
        text(
            l,
            en: "Research and summarize ",
            de: "Recherchiere und fasse zusammen: ",
            es: "Investiga y resume ",
            fr: "Recherche et résume ",
            ja: "次の内容を調べて要約してください：",
            ko: "다음을 조사하고 요약해 주세요: ",
            ptBR: "Pesquise e resuma ",
            ru: "Изучи и кратко опиши: ",
            zh: "请调研并总结："
        )
    }

    static func draftPlan(_ l: Locale) -> String {
        text(
            l,
            en: "Help me plan and draft ",
            de: "Hilf mir beim Planen und Entwerfen: ",
            es: "Ayúdame a planificar y redactar ",
            fr: "Aide-moi à planifier et rédiger ",
            ja: "次の計画と下書きを手伝ってください：",
            ko: "다음의 계획과 초안을 도와주세요: ",
            ptBR: "Me ajude a planejar e redigir ",
            ru: "Помоги спланировать и написать: ",
            zh: "请帮我规划并起草："
        )
    }

    static func draftRoutine(_ l: Locale) -> String {
        text(
            l,
            en: "Set up a routine: ",
            de: "Richte eine Routine ein: ",
            es: "Crea una rutina: ",
            fr: "Crée une routine : ",
            ja: "ルーティンを設定してください：",
            ko: "루틴을 설정해 주세요: ",
            ptBR: "Crie uma rotina: ",
            ru: "Настрой сценарий: ",
            zh: "请设置例行任务："
        )
    }

    static func draftCoding(_ l: Locale) -> String {
        text(
            l,
            en: "Start a coding task: ",
            de: "Starte eine Programmieraufgabe: ",
            es: "Inicia una tarea de código: ",
            fr: "Lance une tâche de code : ",
            ja: "コーディングタスクを開始してください：",
            ko: "코딩 작업을 시작해 주세요: ",
            ptBR: "Inicie uma tarefa de código: ",
            ru: "Начни задачу по коду: ",
            zh: "请开始编程任务："
        )
    }

    static func draftStatus(_ l: Locale) -> String {
        text(
            l,
            en: "Give me a quick status update on ",
            de: "Gib mir ein kurzes Status-Update zu ",
            es: "Dame un resumen rápido del estado de ",
            fr: "Fais-moi un point rapide sur ",
            ja: "次の状況を簡単に教えてください：",
            ko: "다음의 현재 상태를 간단히 알려주세요: ",
            ptBR: "Me dê um status rápido sobre ",
            ru: "Коротко расскажи, как дела с ",
            zh: "请简要汇报以下事项的状态："
        )
    }

    static func draftNextSteps(_ l: Locale) -> String {
        text(
            l,
            en: "Help me plan the next steps for ",
            de: "Hilf mir, die nächsten Schritte zu planen für ",
            es: "Ayúdame a planificar los próximos pasos de ",
            fr: "Aide-moi à planifier la suite pour ",
            ja: "次の件の今後の手順を一緒に計画してください：",
            ko: "다음의 다음 단계를 계획하도록 도와주세요: ",
            ptBR: "Me ajude a planejar os próximos passos de ",
            ru: "Помоги спланировать следующие шаги: ",
            zh: "请帮我规划以下事项的下一步："
        )
    }

    static func messagesWhenBackOnline(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Messages show here once \(name)'s computer is back online.",
            de: "Nachrichten erscheinen hier, sobald der Computer von \(name) wieder online ist.",
            es: "Los mensajes aparecerán aquí cuando el equipo de \(name) vuelva a estar en línea.",
            fr: "Les messages s’afficheront ici quand la machine de \(name) sera de nouveau en ligne.",
            ja: "\(name)のマシンがオンラインに戻ると、ここにメッセージが表示されます。",
            ko: "\(name)의 컴퓨터가 다시 온라인이 되면 여기에 메시지가 표시돼요.",
            ptBR: "As mensagens aparecerão aqui quando o computador de \(name) voltar a ficar online.",
            ru: "Сообщения появятся здесь, когда компьютер бота \(name) снова будет в сети.",
            zh: "\(name) 所在设备重新上线后，消息会显示在这里。"
        )
    }

    static func askBotForAnything(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Ask \(name) for anything. It answers here and starts work in its own threads.",
            de: "Bitte \(name) um alles. Die Antworten kommen hier an, die Arbeit läuft in eigenen Threads.",
            es: "Pídele a \(name) lo que quieras. Responde aquí y trabaja en sus propios hilos.",
            fr: "Demandez ce que vous voulez à \(name). Les réponses arrivent ici et le travail se fait dans ses propres fils.",
            ja: "\(name)に何でも頼んでください。返事はここに届き、作業は専用のスレッドで始まります。",
            ko: "\(name)에게 무엇이든 요청해 보세요. 답변은 여기에 오고, 작업은 별도의 스레드에서 시작해요.",
            ptBR: "Peça qualquer coisa a \(name). As respostas chegam aqui e o trabalho começa em conversas próprias.",
            ru: "Просите \(name) о чём угодно. Ответы приходят сюда, а работа идёт в отдельных тредах.",
            zh: "有任何需要都可以找 \(name)。它会在这里回复，并在自己的线程中开展工作。"
        )
    }

    static func starterPrompts(_ l: Locale) -> String {
        text(
            l,
            en: "Starter prompts",
            de: "Vorschläge für den Einstieg",
            es: "Sugerencias para empezar",
            fr: "Suggestions pour commencer",
            ja: "最初の質問例",
            ko: "시작 예시",
            ptBR: "Sugestões para começar",
            ru: "Примеры запросов",
            zh: "起始提示"
        )
    }
}
