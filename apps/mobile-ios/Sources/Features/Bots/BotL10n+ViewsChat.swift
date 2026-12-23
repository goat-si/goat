import Foundation

/// Copy of the suggestion tray, the target chip and the briefing card.
extension BotL10n {
    static func sectionBots(_ l: Locale) -> String {
        text(
            l,
            en: "Bots",
            de: "Bots",
            es: "Bots",
            fr: "Bots",
            ja: "ボット",
            ko: "봇",
            ptBR: "Bots",
            ru: "Боты",
            zh: "机器人"
        )
    }

    static func sectionMachines(_ l: Locale) -> String {
        text(
            l,
            en: "Machines",
            de: "Maschinen",
            es: "Equipos",
            fr: "Machines",
            ja: "マシン",
            ko: "기기",
            ptBR: "Máquinas",
            ru: "Компьютеры",
            zh: "设备"
        )
    }

    static func sectionThreads(_ l: Locale) -> String {
        text(
            l,
            en: "Threads",
            de: "Threads",
            es: "Hilos",
            fr: "Fils",
            ja: "スレッド",
            ko: "스레드",
            ptBR: "Conversas",
            ru: "Треды",
            zh: "线程"
        )
    }

    static func sectionSkills(_ l: Locale) -> String {
        text(
            l,
            en: "Skills",
            de: "Skills",
            es: "Habilidades",
            fr: "Compétences",
            ja: "スキル",
            ko: "스킬",
            ptBR: "Habilidades",
            ru: "Навыки",
            zh: "技能"
        )
    }

    static func sectionCommands(_ l: Locale) -> String {
        text(
            l,
            en: "Commands",
            de: "Befehle",
            es: "Comandos",
            fr: "Commandes",
            ja: "コマンド",
            ko: "명령어",
            ptBR: "Comandos",
            ru: "Команды",
            zh: "命令"
        )
    }

    static func suggestions(_ l: Locale) -> String {
        text(
            l,
            en: "Suggestions",
            de: "Vorschläge",
            es: "Sugerencias",
            fr: "Suggestions",
            ja: "候補",
            ko: "추천",
            ptBR: "Sugestões",
            ru: "Подсказки",
            zh: "建议"
        )
    }

    static func dismissSuggestions(_ l: Locale) -> String {
        text(
            l,
            en: "Dismiss suggestions",
            de: "Vorschläge schließen",
            es: "Cerrar sugerencias",
            fr: "Fermer les suggestions",
            ja: "候補を閉じる",
            ko: "추천 닫기",
            ptBR: "Fechar sugestões",
            ru: "Закрыть подсказки",
            zh: "关闭建议"
        )
    }

    static func tagBot(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Tag bot \(name)",
            de: "Bot \(name) markieren",
            es: "Etiquetar al bot \(name)",
            fr: "Identifier le bot \(name)",
            ja: "ボット\(name)をタグ付け",
            ko: "봇 \(name) 태그",
            ptBR: "Marcar o bot \(name)",
            ru: "Отметить бота \(name)",
            zh: "提及机器人 \(name)"
        )
    }

    static func mentionThread(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Mention thread \(name)",
            de: "Thread \(name) erwähnen",
            es: "Mencionar el hilo \(name)",
            fr: "Mentionner le fil \(name)",
            ja: "スレッド\(name)をメンション",
            ko: "스레드 \(name) 언급",
            ptBR: "Mencionar a conversa \(name)",
            ru: "Упомянуть тред \(name)",
            zh: "提及线程 \(name)"
        )
    }

    static func mentionMachine(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Mention machine \(name)",
            de: "Computer \(name) erwähnen",
            es: "Mencionar el equipo \(name)",
            fr: "Mentionner la machine \(name)",
            ja: "マシン\(name)をメンション",
            ko: "기기 \(name) 언급",
            ptBR: "Mencionar a máquina \(name)",
            ru: "Упомянуть компьютер \(name)",
            zh: "提及设备 \(name)"
        )
    }

    static func insertItem(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Insert \(name)",
            de: "\(name) einfügen",
            es: "Insertar \(name)",
            fr: "Insérer \(name)",
            ja: "\(name)を挿入",
            ko: "\(name) 삽입",
            ptBR: "Inserir \(name)",
            ru: "Вставить \(name)",
            zh: "插入 \(name)"
        )
    }

    static func toBot(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "To \(name)",
            de: "An \(name)",
            es: "Para \(name)",
            fr: "À \(name)",
            ja: "宛先：\(name)",
            ko: "받는 봇: \(name)",
            ptBR: "Para \(name)",
            ru: "Кому: \(name)",
            zh: "发给 \(name)"
        )
    }

    static func sendingTo(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Sending to \(name)",
            de: "Wird an \(name) gesendet",
            es: "Enviando a \(name)",
            fr: "Envoi à \(name)",
            ja: "\(name)に送信します",
            ko: "\(name)에게 보내요",
            ptBR: "Enviando para \(name)",
            ru: "Отправка боту \(name)",
            zh: "正在发给 \(name)"
        )
    }

    static func stopSendingTo(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Stop sending to \(name)",
            de: "Nicht mehr an \(name) senden",
            es: "Dejar de enviar a \(name)",
            fr: "Ne plus envoyer à \(name)",
            ja: "\(name)への送信をやめる",
            ko: "\(name)에게 보내기 중단",
            ptBR: "Parar de enviar para \(name)",
            ru: "Не отправлять боту \(name)",
            zh: "不再发给 \(name)"
        )
    }

    static func noActiveBot(named handle: String, _ l: Locale) -> String {
        text(
            l,
            en: "No active bot is named \(handle). Pick one from the @ list.",
            de: "Kein aktiver Bot heißt \(handle). Wähle einen aus der @-Liste.",
            es: "Ningún bot activo se llama \(handle). Elige uno en la lista @.",
            fr: "Aucun bot actif ne s’appelle \(handle). Choisissez-en un dans la liste @.",
            ja: "\(handle)という名前の有効なボットはありません。@ の一覧から選んでください。",
            ko: "\(handle)(이)라는 활성 봇이 없어요. @ 목록에서 선택해 주세요.",
            ptBR: "Nenhum bot ativo se chama \(handle). Escolha um na lista @.",
            ru: "Нет активного бота с именем \(handle). Выберите из списка @.",
            zh: "没有名为 \(handle) 的可用机器人。请从 @ 列表中选择。"
        )
    }

    static func morningBriefing(_ l: Locale) -> String {
        text(
            l,
            en: "Morning briefing",
            de: "Morgen-Briefing",
            es: "Resumen matutino",
            fr: "Briefing du matin",
            ja: "朝のブリーフィング",
            ko: "아침 브리핑",
            ptBR: "Resumo da manhã",
            ru: "Утренняя сводка",
            zh: "晨间简报"
        )
    }

    static func contextualNudge(_ l: Locale) -> String {
        text(
            l,
            en: "Contextual nudge",
            de: "Hinweis zum Kontext",
            es: "Aviso contextual",
            fr: "Rappel contextuel",
            ja: "状況に応じたお知らせ",
            ko: "상황별 알림",
            ptBR: "Aviso contextual",
            ru: "Напоминание по ситуации",
            zh: "情境提醒"
        )
    }

    static func dismissBriefing(_ l: Locale) -> String {
        text(
            l,
            en: "Dismiss briefing",
            de: "Briefing ausblenden",
            es: "Descartar el resumen",
            fr: "Masquer le briefing",
            ja: "ブリーフィングを閉じる",
            ko: "브리핑 닫기",
            ptBR: "Dispensar o resumo",
            ru: "Скрыть сводку",
            zh: "忽略简报"
        )
    }

    static func showHidden(_ count: Int, _ l: Locale) -> String {
        text(
            l,
            en: "Show \(count) more",
            de: "Mehr anzeigen (\(count))",
            es: "Mostrar más (\(count))",
            fr: "Afficher plus (\(count))",
            ja: "さらに表示 (\(count))",
            ko: "더 보기 (\(count))",
            ptBR: "Mostrar mais (\(count))",
            ru: "Показать ещё (\(count))",
            zh: "显示更多 (\(count))"
        )
    }

    static func whyThisFired(_ l: Locale) -> String {
        text(
            l,
            en: "Why this fired",
            de: "Warum ausgelöst?",
            es: "Por qué se activó",
            fr: "Pourquoi ce signal",
            ja: "通知された理由",
            ko: "알림 이유",
            ptBR: "Por que foi acionado",
            ru: "Почему сработало",
            zh: "触发原因"
        )
    }

    static func openThread(_ l: Locale) -> String {
        text(
            l,
            en: "Open thread",
            de: "Thread öffnen",
            es: "Abrir hilo",
            fr: "Ouvrir le fil",
            ja: "スレッドを開く",
            ko: "스레드 열기",
            ptBR: "Abrir conversa",
            ru: "Открыть тред",
            zh: "打开线程"
        )
    }

    static func openPR(_ l: Locale) -> String {
        text(
            l,
            en: "Open PR",
            de: "PR öffnen",
            es: "Abrir PR",
            fr: "Ouvrir la PR",
            ja: "PRを開く",
            ko: "PR 열기",
            ptBR: "Abrir PR",
            ru: "Открыть PR",
            zh: "打开 PR"
        )
    }

    static func snooze(_ l: Locale) -> String {
        text(
            l,
            en: "Snooze",
            de: "Später erinnern",
            es: "Posponer",
            fr: "Reporter",
            ja: "スヌーズ",
            ko: "다시 알림",
            ptBR: "Adiar",
            ru: "Отложить",
            zh: "稍后提醒"
        )
    }

    static func mute(_ l: Locale) -> String {
        text(
            l,
            en: "Mute",
            de: "Stummschalten",
            es: "Silenciar",
            fr: "Mettre en sourdine",
            ja: "ミュート",
            ko: "알림 끄기",
            ptBR: "Silenciar",
            ru: "Отключить",
            zh: "静音"
        )
    }

    static func oneHour(_ l: Locale) -> String {
        text(
            l,
            en: "1 hour",
            de: "1 Stunde",
            es: "1 hora",
            fr: "1 heure",
            ja: "1時間",
            ko: "1시간",
            ptBR: "1 hora",
            ru: "1 час",
            zh: "1 小时"
        )
    }

    static func fourHours(_ l: Locale) -> String {
        text(
            l,
            en: "4 hours",
            de: "4 Stunden",
            es: "4 horas",
            fr: "4 heures",
            ja: "4時間",
            ko: "4시간",
            ptBR: "4 horas",
            ru: "4 часа",
            zh: "4 小时"
        )
    }

    static func tomorrowMorning(_ l: Locale) -> String {
        text(
            l,
            en: "Tomorrow morning",
            de: "Morgen früh",
            es: "Mañana por la mañana",
            fr: "Demain matin",
            ja: "明日の朝",
            ko: "내일 아침",
            ptBR: "Amanhã de manhã",
            ru: "Завтра утром",
            zh: "明天早上"
        )
    }

    static func triggerScheduled(_ l: Locale) -> String {
        text(
            l,
            en: "Scheduled",
            de: "Geplant",
            es: "Programado",
            fr: "Planifié",
            ja: "スケジュール",
            ko: "예약",
            ptBR: "Agendado",
            ru: "По расписанию",
            zh: "定时"
        )
    }

    static func triggerEvent(_ l: Locale) -> String {
        text(
            l,
            en: "Event",
            de: "Ereignis",
            es: "Evento",
            fr: "Événement",
            ja: "イベント",
            ko: "이벤트",
            ptBR: "Evento",
            ru: "Событие",
            zh: "事件"
        )
    }

    static func triggerManual(_ l: Locale) -> String {
        text(
            l,
            en: "Manual",
            de: "Manuell",
            es: "Manual",
            fr: "Manuel",
            ja: "手動",
            ko: "수동",
            ptBR: "Manual",
            ru: "Вручную",
            zh: "手动"
        )
    }

    static func trigger(_ value: String, _ l: Locale) -> String {
        text(
            l,
            en: "Trigger: \(value)",
            de: "Auslöser: \(value)",
            es: "Activador: \(value)",
            fr: "Déclencheur : \(value)",
            ja: "トリガー：\(value)",
            ko: "실행 조건: \(value)",
            ptBR: "Gatilho: \(value)",
            ru: "Триггер: \(value)",
            zh: "触发方式：\(value)"
        )
    }

    static func sources(_ value: String, _ l: Locale) -> String {
        text(
            l,
            en: "Sources: \(value)",
            de: "Quellen: \(value)",
            es: "Fuentes: \(value)",
            fr: "Sources : \(value)",
            ja: "情報源：\(value)",
            ko: "출처: \(value)",
            ptBR: "Fontes: \(value)",
            ru: "Источники: \(value)",
            zh: "来源：\(value)"
        )
    }

    static func incomplete(_ value: String, _ l: Locale) -> String {
        text(
            l,
            en: "Incomplete: \(value)",
            de: "Unvollständig: \(value)",
            es: "Incompleto: \(value)",
            fr: "Incomplet : \(value)",
            ja: "未完了：\(value)",
            ko: "일부만 확인: \(value)",
            ptBR: "Incompleto: \(value)",
            ru: "Неполные данные: \(value)",
            zh: "不完整：\(value)"
        )
    }
}
