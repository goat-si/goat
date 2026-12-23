import Foundation

extension GoatBotHomeL10n {
    // MARK: - Channels Status

    public static func channelsStatus(_ state: GoatBotChannelsState, locale: Locale) -> String {
        let english = goatBotChannelsStatusText(state)
        switch state {
        case .checking:
            return BotL10n.text(
                locale, en: english, de: "Wird geprüft…", es: "Comprobando…", fr: "Vérification…", ja: "確認中…",
                ko: "확인 중…", ptBR: "Verificando…", ru: "Проверка…", zh: "检查中…")
        case .noComputer:
            return BotL10n.text(
                locale, en: english, de: "Kein Computer gekoppelt", es: "Ningún equipo vinculado",
                fr: "Aucun ordinateur associé", ja: "ペアリングされたコンピューターなし", ko: "연결된 컴퓨터 없음",
                ptBR: "Nenhum computador pareado", ru: "Нет подключённых компьютеров", zh: "没有已配对的电脑")
        case .offline:
            return BotL10n.text(
                locale, en: english, de: "Computer offline", es: "Equipo sin conexión", fr: "Ordinateur hors ligne",
                ja: "コンピューターはオフライン", ko: "컴퓨터 오프라인", ptBR: "Computador off-line", ru: "Компьютер не в сети",
                zh: "电脑离线")
        case .legacySlack:
            return BotL10n.text(
                locale, en: english, de: "In der Desktop-App einrichten", es: "Configurar en la app de escritorio",
                fr: "À configurer dans l’app de bureau", ja: "デスクトップアプリで設定", ko: "데스크톱 앱에서 설정",
                ptBR: "Configure no app para computador", ru: "Настройте в приложении для компьютера",
                zh: "请在桌面应用中设置")
        case .unreadable:
            return BotL10n.text(
                locale, en: english, de: "Kanaleinstellungen konnten nicht gelesen werden",
                es: "No se pudieron leer los ajustes de canales", fr: "Impossible de lire les réglages des canaux",
                ja: "チャンネル設定を読み込めませんでした", ko: "채널 설정을 불러오지 못했습니다", ptBR: "Não foi possível ler os ajustes de canais",
                ru: "Не удалось прочитать настройки каналов", zh: "无法读取频道设置")
        case .ready(let connections):
            if connections.isEmpty {
                return BotL10n.text(
                    locale, en: english, de: "Slack, Discord oder Telegram verbinden",
                    es: "Conecta Slack, Discord o Telegram", fr: "Connectez Slack, Discord ou Telegram",
                    ja: "Slack、Discord、Telegram を接続", ko: "Slack, Discord 또는 Telegram 연결",
                    ptBR: "Conecte Slack, Discord ou Telegram", ru: "Подключите Slack, Discord или Telegram",
                    zh: "连接 Slack、Discord 或 Telegram")
            }
            let active = connections.filter(\.isConnected).count
            if active == 0 {
                return BotL10n.text(
                    locale, en: english, de: "Eingerichtete Kanäle: \(connections.count)",
                    es: "Canales configurados: \(connections.count)", fr: "Canaux configurés : \(connections.count)",
                    ja: "設定済みチャンネル: \(connections.count)", ko: "\(connections.count)개 채널 설정됨",
                    ptBR: "Canais configurados: \(connections.count)", ru: "Настроено каналов: \(connections.count)",
                    zh: "已设置频道：\(connections.count)")
            }
            return BotL10n.text(
                locale, en: english, de: "Verbunden: \(active)", es: "Conectados: \(active)",
                fr: "Connectés : \(active)", ja: "接続済み: \(active)", ko: "\(active)개 연결됨",
                ptBR: "Conectados: \(active)", ru: "Подключено: \(active)", zh: "已连接：\(active)")
        }
    }

    public static func legacySlackStatus(_ status: GoatBotLegacySlackStatus, locale: Locale) -> String {
        let english = status.label
        switch status {
        case .checking:
            return BotL10n.text(
                locale, en: english, de: "Wird geprüft…", es: "Comprobando…", fr: "Vérification…", ja: "確認中…",
                ko: "확인 중…", ptBR: "Verificando…", ru: "Проверка…", zh: "检查中…")
        case .noComputer:
            return BotL10n.text(
                locale, en: english, de: "Kein Computer gekoppelt", es: "Ningún equipo vinculado",
                fr: "Aucun ordinateur associé", ja: "ペアリングされたコンピューターなし", ko: "연결된 컴퓨터 없음",
                ptBR: "Nenhum computador pareado", ru: "Нет подключённых компьютеров", zh: "没有已配对的电脑")
        case .offline:
            return BotL10n.text(
                locale, en: english, de: "Computer offline", es: "Equipo sin conexión", fr: "Ordinateur hors ligne",
                ja: "コンピューターはオフライン", ko: "컴퓨터 오프라인", ptBR: "Computador off-line", ru: "Компьютер не в сети",
                zh: "电脑离线")
        case .unsupported:
            return BotL10n.text(
                locale, en: english, de: "Auf diesem Computer nicht verfügbar", es: "No disponible en este equipo",
                fr: "Non disponible sur cet ordinateur", ja: "このコンピューターでは利用できません", ko: "이 컴퓨터에서 지원되지 않음",
                ptBR: "Não disponível neste computador", ru: "Недоступно на этом компьютере", zh: "此电脑不支持")
        case .desktopOnly:
            return BotL10n.text(
                locale, en: english, de: "In der Desktop-App einrichten", es: "Configurar en la app de escritorio",
                fr: "À configurer dans l’app de bureau", ja: "デスクトップアプリで設定", ko: "데스크톱 앱에서 설정",
                ptBR: "Configure no app para computador", ru: "Настройте в приложении для компьютера",
                zh: "请在桌面应用中设置")
        case .unreadable:
            return BotL10n.text(
                locale, en: english, de: "Slack-Einstellungen konnten nicht gelesen werden",
                es: "No se pudieron leer los ajustes de Slack", fr: "Impossible de lire les réglages Slack",
                ja: "Slack の設定を読み込めませんでした", ko: "Slack 설정을 불러오지 못했습니다",
                ptBR: "Não foi possível ler os ajustes do Slack", ru: "Не удалось прочитать настройки Slack",
                zh: "无法读取 Slack 设置")
        case .notSetUp:
            return BotL10n.text(
                locale, en: english, de: "Nicht eingerichtet", es: "Sin configurar", fr: "Non configuré", ja: "未設定",
                ko: "미설정", ptBR: "Não configurado", ru: "Не настроено", zh: "未设置")
        case .connected:
            return BotL10n.text(
                locale, en: english, de: "Verbunden", es: "Conectado", fr: "Connecté", ja: "接続済み", ko: "연결됨",
                ptBR: "Conectado", ru: "Подключено", zh: "已连接")
        case .connecting:
            return BotL10n.text(
                locale, en: english, de: "Verbindung wird hergestellt", es: "Conectando", fr: "Connexion", ja: "接続中",
                ko: "연결 중", ptBR: "Conectando", ru: "Подключение", zh: "连接中")
        case .reconnecting:
            return BotL10n.text(
                locale, en: english, de: "Verbindung wird wiederhergestellt", es: "Reconectando", fr: "Reconnexion",
                ja: "再接続中", ko: "다시 연결 중", ptBR: "Reconectando", ru: "Переподключение", zh: "重新连接中")
        case .failing:
            return BotL10n.text(
                locale, en: english, de: "Fehler", es: "Error", fr: "Erreur", ja: "エラー", ko: "오류", ptBR: "Erro",
                ru: "Ошибка", zh: "错误")
        case .off:
            return BotL10n.text(
                locale, en: english, de: "Aus", es: "Desactivado", fr: "Désactivé", ja: "オフ", ko: "꺼짐",
                ptBR: "Desativado", ru: "Выкл.", zh: "已关闭")
        }
    }

    // MARK: - Active Work Pill

    public static func activeWorkPillLabel(items: [GoatBotActiveWorkItem], locale: Locale) -> String {
        guard let first = items.first else { return "" }
        let trimmed = first.title.trimmingCharacters(in: .whitespacesAndNewlines)
        if items.count > 1 {
            let title = trimmed.isEmpty
                ? BotL10n.text(
                      locale, en: "Task", de: "Aufgabe", es: "Tarea", fr: "Tâche", ja: "タスク", ko: "작업",
                      ptBR: "Tarefa", ru: "Задача", zh: "任务")
                : trimmed
            let more = items.count - 1
            return BotL10n.text(
                locale, en: "\(items.count) tasks running · \(title) +\(more)",
                de: "Laufende Aufgaben: \(items.count) · \(title) +\(more)",
                es: "Tareas en curso: \(items.count) · \(title) +\(more)",
                fr: "Tâches en cours : \(items.count) · \(title) +\(more)",
                ja: "実行中のタスク: \(items.count) · \(title) +\(more)", ko: "\(items.count)개 작업 중 · \(title) +\(more)",
                ptBR: "Tarefas em execução: \(items.count) · \(title) +\(more)",
                ru: "Выполняется задач: \(items.count) · \(title) +\(more)",
                zh: "运行中的任务：\(items.count) · \(title) +\(more)")
        }
        if trimmed.isEmpty {
            return BotL10n.text(
                locale, en: "Working in background", de: "Arbeitet im Hintergrund", es: "Trabajando en segundo plano",
                fr: "Travail en arrière-plan", ja: "バックグラウンドで作業中", ko: "봇 작업 중", ptBR: "Trabalhando em segundo plano",
                ru: "Работает в фоне", zh: "后台运行中")
        }
        return BotL10n.text(
            locale, en: "1 task running · \(trimmed)", de: "Aufgabe läuft · \(trimmed)",
            es: "Tarea en curso · \(trimmed)", fr: "Tâche en cours · \(trimmed)", ja: "作業中 · \(trimmed)",
            ko: "작업 중 · \(trimmed)", ptBR: "Tarefa em execução · \(trimmed)", ru: "Выполняется задача · \(trimmed)",
            zh: "任务运行中 · \(trimmed)")
    }

    public static func activeWorkAccessibilityLabel(items: [GoatBotActiveWorkItem], locale: Locale) -> String {
        if items.count > 1 {
            return BotL10n.text(
                locale, en: "\(items.count) tasks running. Show them",
                de: "Laufende Aufgaben: \(items.count). Anzeigen", es: "Tareas en curso: \(items.count). Mostrarlas",
                fr: "Tâches en cours : \(items.count). Les afficher", ja: "実行中のタスク \(items.count)件を表示",
                ko: "실행 중인 작업 \(items.count)개 보기", ptBR: "Tarefas em execução: \(items.count). Mostrar",
                ru: "Выполняется задач: \(items.count). Показать", zh: "查看运行中的任务：\(items.count)")
        }
        let title = items.first?.title.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if title.isEmpty {
            return BotL10n.text(
                locale, en: "Open running task", de: "Laufende Aufgabe öffnen", es: "Abrir la tarea en curso",
                fr: "Ouvrir la tâche en cours", ja: "実行中のボットのタスクを開く", ko: "실행 중인 봇 작업 열기",
                ptBR: "Abrir a tarefa em execução", ru: "Открыть выполняющуюся задачу", zh: "打开运行中的机器人任务")
        }
        return BotL10n.text(
            locale, en: "Open running task \(title)", de: "Laufende Aufgabe öffnen: \(title)",
            es: "Abrir la tarea en curso: \(title)", fr: "Ouvrir la tâche en cours : \(title)",
            ja: "実行中のタスクを開く: \(title)", ko: "실행 중인 작업 열기: \(title)", ptBR: "Abrir a tarefa em execução: \(title)",
            ru: "Открыть выполняющуюся задачу: \(title)", zh: "打开运行中的任务：\(title)")
    }
}
