import Foundation

/// Names of things without one, the older history of a chat, face colors, and why a call was refused.
extension BotL10n {
    static func untitledThread(_ l: Locale) -> String {
        text(
            l, en: "Untitled thread", de: "Unbenannter Thread", es: "Hilo sin título", fr: "Fil sans titre", ja: "無題のスレッド",
            ko: "제목 없는 스레드", ptBR: "Conversa sem título", ru: "Тред без названия", zh: "无标题会话"
        )
    }

    /// Nil for a thread without a title. The thread list fills an empty title in with the English words.
    static func ownTitle(_ title: String?, source: String? = nil) -> String? {
        let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty || (source == nil && trimmed == "Untitled thread") ? nil : trimmed
    }

    /// A thread's title as it shows.
    static func threadTitle(_ title: String, _ l: Locale) -> String { ownTitle(title) ?? untitledThread(l) }

    static func loadEarlierMessages(_ l: Locale) -> String {
        text(
            l, en: "Load earlier messages", de: "Frühere Nachrichten laden", es: "Cargar mensajes anteriores",
            fr: "Charger les messages précédents", ja: "以前のメッセージを読み込む", ko: "이전 메시지 불러오기",
            ptBR: "Carregar mensagens anteriores", ru: "Загрузить более ранние сообщения", zh: "加载更早的消息"
        )
    }

    static func loadingEarlierMessages(_ l: Locale) -> String {
        text(
            l, en: "Loading earlier messages…", de: "Frühere Nachrichten werden geladen…", es: "Cargando mensajes anteriores…",
            fr: "Chargement des messages précédents…", ja: "以前のメッセージを読み込んでいます…", ko: "이전 메시지 불러오는 중…",
            ptBR: "Carregando mensagens anteriores…", ru: "Загрузка более ранних сообщений…", zh: "正在加载更早的消息…"
        )
    }

    static func earlierMessagesFailed(_ l: Locale) -> String {
        text(
            l, en: "Couldn't load earlier messages · Tap to retry",
            de: "Frühere Nachrichten konnten nicht geladen werden · Zum Wiederholen tippen",
            es: "No se pudieron cargar los mensajes anteriores · Toca para reintentar",
            fr: "Impossible de charger les messages précédents · Touchez pour réessayer",
            ja: "以前のメッセージを読み込めませんでした · タップして再試行", ko: "이전 메시지를 불러오지 못했어요 · 탭하여 다시 시도",
            ptBR: "Não foi possível carregar as mensagens anteriores · Toque para tentar de novo",
            ru: "Не удалось загрузить более ранние сообщения · Нажмите, чтобы повторить", zh: "无法加载更早的消息 · 点按重试"
        )
    }

    /// The name is the English name of a color in the member editor.
    static func faceColor(_ name: String, _ l: Locale) -> String {
        switch name {
        case "Zinc": text(l, en: name, de: "Zink", es: "Zinc", fr: "Zinc", ja: "亜鉛", ko: "아연", ptBR: "Zinco", ru: "Цинк", zh: "锌灰")
        case "Slate": text(l, en: name, de: "Schiefer", es: "Pizarra", fr: "Ardoise", ja: "スレート", ko: "슬레이트", ptBR: "Ardósia", ru: "Сланец", zh: "石板灰")
        case "Stone": text(l, en: name, de: "Stein", es: "Piedra", fr: "Pierre", ja: "石", ko: "돌", ptBR: "Pedra", ru: "Камень", zh: "岩石")
        case "Clay": text(l, en: name, de: "Ton", es: "Arcilla", fr: "Argile", ja: "粘土", ko: "점토", ptBR: "Argila", ru: "Глина", zh: "陶土")
        case "Ember": text(l, en: name, de: "Glut", es: "Brasa", fr: "Braise", ja: "残り火", ko: "잉걸불", ptBR: "Brasa", ru: "Уголёк", zh: "余烬")
        case "Wheat": text(l, en: name, de: "Weizen", es: "Trigo", fr: "Blé", ja: "小麦", ko: "밀", ptBR: "Trigo", ru: "Пшеница", zh: "小麦")
        case "Moss": text(l, en: name, de: "Moos", es: "Musgo", fr: "Mousse", ja: "苔", ko: "이끼", ptBR: "Musgo", ru: "Мох", zh: "苔藓")
        case "Glacier": text(l, en: name, de: "Gletscher", es: "Glaciar", fr: "Glacier", ja: "氷河", ko: "빙하", ptBR: "Geleira", ru: "Ледник", zh: "冰川")
        case "Dusk": text(l, en: name, de: "Dämmerung", es: "Crepúsculo", fr: "Crépuscule", ja: "夕暮れ", ko: "황혼", ptBR: "Crepúsculo", ru: "Сумерки", zh: "暮色")
        case "Heather": text(l, en: name, de: "Heide", es: "Brezo", fr: "Bruyère", ja: "ヘザー", ko: "헤더", ptBR: "Urze", ru: "Вереск", zh: "石楠")
        default: name
        }
    }

    // MARK: - Why a call was refused

    static func computerOffline(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "Machine \(name) is offline.", de: "\(name) ist offline.", es: "\(name) está sin conexión.",
            fr: "\(name) est hors ligne.", ja: "\(name)はオフラインです。", ko: "\(name)이(가) 오프라인입니다.",
            ptBR: "\(name) está offline.", ru: "\(name) не в сети.", zh: "\(name)处于离线状态。"
        )
    }

    /// Stands for every "Permission required to …" of the client, which name the action in English.
    static func notPermitted(_ l: Locale) -> String {
        text(
            l, en: "This device does not have permission to do that.", de: "Dieses Gerät hat dafür keine Berechtigung.",
            es: "Este dispositivo no tiene permiso para hacer eso.", fr: "Cet appareil n’a pas l’autorisation de faire cela.",
            ja: "このデバイスにはその操作の権限がありません。", ko: "이 기기에는 그 작업을 할 권한이 없어요.",
            ptBR: "Este dispositivo não tem permissão para fazer isso.", ru: "У этого устройства нет разрешения на это действие.",
            zh: "此设备没有执行该操作的权限。"
        )
    }

    static func pairToManageRoutines(_ host: String, _ l: Locale) -> String {
        text(
            l, en: "Pair directly with \(host) to manage routines on that computer.",
            de: "Kopple dieses Gerät direkt mit \(host), um Routinen auf diesem Computer zu verwalten.",
            es: "Empareja este dispositivo directamente con \(host) para gestionar las rutinas de ese equipo.",
            fr: "Appairez cet appareil directement avec \(host) pour gérer les routines de cette machine.",
            ja: "そのマシンのルーティンを管理するには、\(host)と直接ペアリングしてください。",
            ko: "그 컴퓨터의 루틴을 관리하려면 \(host)에 직접 페어링하세요.",
            ptBR: "Pareie este dispositivo diretamente com \(host) para gerenciar as rotinas desse computador.",
            ru: "Чтобы управлять рутинами на том компьютере, подключите это устройство напрямую к \(host).",
            zh: "要管理该设备上的例行任务，请直接与\(host)配对。"
        )
    }

    static func pairToReviewProposals(_ host: String, _ l: Locale) -> String {
        text(
            l, en: "Pair directly with \(host) to review bot proposals.",
            de: "Kopple dieses Gerät direkt mit \(host), um Bot-Vorschläge zu prüfen.",
            es: "Empareja este dispositivo directamente con \(host) para revisar las propuestas del bot.",
            fr: "Appairez cet appareil directement avec \(host) pour examiner les propositions du bot.",
            ja: "ボットの提案を確認するには、\(host)と直接ペアリングしてください。", ko: "봇의 제안을 검토하려면 \(host)에 직접 페어링하세요.",
            ptBR: "Pareie este dispositivo diretamente com \(host) para revisar as propostas do bot.",
            ru: "Чтобы просматривать предложения бота, подключите это устройство напрямую к \(host).", zh: "要查看机器人的提议，请直接与\(host)配对。"
        )
    }

    static func pairToPreviewFiles(_ host: String, _ l: Locale) -> String {
        text(
            l, en: "Pair directly with \(host) to preview bot files.",
            de: "Kopple dieses Gerät direkt mit \(host), um Bot-Dateien anzusehen.",
            es: "Empareja este dispositivo directamente con \(host) para ver los archivos del bot.",
            fr: "Appairez cet appareil directement avec \(host) pour voir les fichiers du bot.",
            ja: "ボットのファイルをプレビューするには、\(host)と直接ペアリングしてください。", ko: "봇 파일을 미리 보려면 \(host)에 직접 페어링하세요.",
            ptBR: "Pareie este dispositivo diretamente com \(host) para ver os arquivos do bot.",
            ru: "Чтобы просматривать файлы бота, подключите это устройство напрямую к \(host).", zh: "要预览机器人的文件，请直接与\(host)配对。"
        )
    }

    static func sendQueuedDenied(_ l: Locale) -> String {
        text(
            l, en: "Permission required to send queued messages.",
            de: "Zum Senden wartender Nachrichten ist eine Berechtigung erforderlich.",
            es: "Se necesita permiso para enviar los mensajes en cola.",
            fr: "Une autorisation est requise pour envoyer les messages en attente.",
            ja: "待機中のメッセージを送信するには権限が必要です。", ko: "대기 중인 메시지를 보내려면 권한이 필요해요.",
            ptBR: "É necessária permissão para enviar as mensagens na fila.",
            ru: "Для отправки сообщений из очереди требуется разрешение.", zh: "需要权限才能发送排队的消息。"
        )
    }
}
