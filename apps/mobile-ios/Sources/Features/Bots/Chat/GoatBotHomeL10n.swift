import Foundation

/// Locale-aware copy for GOAT Bot Home, Routines, Channels, and the Active Work pill in all nine app languages.
/// Strings with a `GoatL10nKey` come from the catalog, the rest go through `BotL10n`, so
/// `Resources/Localizable.xcstrings` <-> `GoatL10nKey` <-> Android `strings.xml` stay in 1:1 parity.
public enum GoatBotHomeL10n {
    public static func isKorean(_ locale: Locale) -> Bool {
        GoatSupportedLocale.resolve(from: locale) == .ko
    }

    // MARK: - Section Headers & Overview

    public static func workTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Work", de: "Aufgaben", es: "Trabajo", fr: "Travail", ja: "作業", ko: "작업", ptBR: "Trabalho",
            ru: "Задачи", zh: "工作")
    }

    public static func routinesTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Routines", de: "Routinen", es: "Rutinas", fr: "Routines", ja: "ルーティン", ko: "루틴",
            ptBR: "Rotinas", ru: "Рутины", zh: "例行任务")
    }

    public static func computersTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Computers", de: "Computer", es: "Equipos", fr: "Ordinateurs", ja: "コンピューター", ko: "컴퓨터",
            ptBR: "Computadores", ru: "Компьютеры", zh: "电脑")
    }

    public static func channelsTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Channels", de: "Kanäle", es: "Canales", fr: "Canaux", ja: "チャンネル", ko: "채널", ptBR: "Canais",
            ru: "Каналы", zh: "频道")
    }

    public static func botSettingsAction(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Bot settings", de: "Bot-Einstellungen", es: "Ajustes del bot", fr: "Réglages du bot",
            ja: "ボット設定", ko: "봇 설정", ptBR: "Ajustes do bot", ru: "Настройки бота", zh: "机器人设置")
    }

    public static func memoryAction(locale: Locale) -> String { GoatL10n.string(.memoryTitle, locale: locale) }

    public static func manageAction(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Manage", de: "Verwalten", es: "Gestionar", fr: "Gérer", ja: "管理", ko: "관리",
            ptBR: "Gerenciar", ru: "Управление", zh: "管理")
    }

    public static func connectAction(locale: Locale) -> String { GoatL10n.string(.actionConnect, locale: locale) }

    public static func pairComputerAction(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Pair", de: "Koppeln", es: "Vincular", fr: "Associer", ja: "ペアリング", ko: "기기 연결",
            ptBR: "Parear", ru: "Подключить", zh: "配对")
    }

    public static func onlineBadge(locale: Locale) -> String { GoatL10n.string(.commonOnline, locale: locale) }
    public static func offlineBadge(locale: Locale) -> String { GoatL10n.string(.commonOffline, locale: locale) }

    public static func needsYouTitle(count: Int, locale: Locale) -> String {
        let title = BotL10n.text(
            locale, en: "Needs you", de: "Eingriff nötig", es: "Requiere tu atención", fr: "À traiter", ja: "対応が必要",
            ko: "확인이 필요해요", ptBR: "Precisa de você", ru: "Требуется ваше участие", zh: "待你处理")
        return count > 0 ? "\(title) · \(count)" : title
    }

    public static func needsYouOffline(computer: String, locale: Locale) -> String {
        let name = computer.trimmingCharacters(in: .whitespacesAndNewlines)
        let host = name.isEmpty
            ? BotL10n.text(
                  locale, en: "computer", de: "Computer", es: "el equipo", fr: "l’ordinateur", ja: "コンピューター",
                  ko: "컴퓨터", ptBR: "o computador", ru: "компьютер", zh: "电脑")
            : computer
        return BotL10n.text(
            locale, en: "Needs you · unavailable while \(host) is offline",
            de: "Eingriff nötig · nicht verfügbar, solange \(host) offline ist",
            es: "Requiere tu atención · no disponible mientras \(host) esté sin conexión",
            fr: "À traiter · indisponible tant que \(host) est hors ligne", ja: "対応が必要 · \(host)がオフラインのため利用できません",
            ko: "확인이 필요해요 · \(host) 오프라인", ptBR: "Precisa de você · indisponível enquanto \(host) estiver off-line",
            ru: "Требуется ваше участие · недоступно, пока \(host) не в сети", zh: "待你处理 · \(host)离线，暂不可用")
    }

    public static func workEmpty(botName: String, locale: Locale) -> String {
        BotL10n.text(
            locale, en: "No recent work for \(botName).", de: "Keine aktuellen Aufgaben für \(botName).",
            es: "No hay trabajo reciente de \(botName).", fr: "Aucun travail récent pour \(botName).",
            ja: "\(botName)の最近の作業はありません。", ko: "\(botName)의 최근 작업이 없습니다.",
            ptBR: "Nenhum trabalho recente de \(botName).", ru: "У бота \(botName) нет недавних задач.",
            zh: "\(botName)暂无最近工作。")
    }

    public static func computersOnlineSummary(online: Int, total: Int, locale: Locale) -> String {
        if total == 0 {
            return BotL10n.text(
                locale, en: "No computers paired", de: "Keine Computer gekoppelt", es: "No hay equipos vinculados",
                fr: "Aucun ordinateur associé", ja: "ペアリングされたコンピューターはありません", ko: "연결된 기기가 없습니다",
                ptBR: "Nenhum computador pareado", ru: "Нет подключённых компьютеров", zh: "没有已配对的电脑")
        }
        return BotL10n.text(
            locale, en: "\(online) of \(total) computers online", de: "Computer online: \(online)/\(total)",
            es: "Equipos en línea: \(online)/\(total)", fr: "Ordinateurs en ligne : \(online)/\(total)",
            ja: "オンラインのコンピューター: \(online)/\(total)", ko: "연결된 기기 \(total)대 중 \(online)대 온라인",
            ptBR: "Computadores on-line: \(online)/\(total)", ru: "Компьютеры в сети: \(online)/\(total)",
            zh: "在线电脑：\(online)/\(total)")
    }
}
