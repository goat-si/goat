import Foundation

/// Copy of the Bots tab state cards, the New bot gate and the New bot sheet.
extension BotL10n {
    static func syncingBots(_ l: Locale) -> String {
        text(
            l,
            en: "Syncing your bots and recent activity.",
            de: "Deine Bots und letzten Aktivitäten werden synchronisiert.",
            es: "Sincronizando tus bots y la actividad reciente.",
            fr: "Synchronisation de vos bots et de l’activité récente.",
            ja: "ボットと最近のアクティビティを同期しています。",
            ko: "봇과 최근 활동을 동기화하는 중입니다.",
            ptBR: "Sincronizando seus bots e a atividade recente.",
            ru: "Синхронизация ботов и недавней активности.",
            zh: "正在同步你的机器人和最近活动。"
        )
    }

    static func tryAgain(_ l: Locale) -> String {
        text(
            l,
            en: "Try again",
            de: "Erneut versuchen",
            es: "Reintentar",
            fr: "Réessayer",
            ja: "再試行",
            ko: "다시 시도",
            ptBR: "Tentar novamente",
            ru: "Повторить",
            zh: "重试"
        )
    }

    static func manageMachines(_ l: Locale) -> String {
        text(
            l,
            en: "Manage machines",
            de: "Computer verwalten",
            es: "Gestionar equipos",
            fr: "Gérer les machines",
            ja: "マシンを管理",
            ko: "기기 관리",
            ptBR: "Gerenciar máquinas",
            ru: "Управление компьютерами",
            zh: "管理设备"
        )
    }

    static func offlineBody(_ l: Locale) -> String {
        text(
            l,
            en: "Check that GOAT Desktop is awake and reachable, or open Machines to inspect connection status.",
            de: "Prüfe, ob GOAT Desktop aktiv und erreichbar ist, oder öffne „Maschinen“, um den Verbindungsstatus zu prüfen.",
            es: "Comprueba que GOAT Desktop esté activo y accesible, o abre Equipos para revisar el estado de la conexión.",
            fr: "Vérifiez que GOAT Desktop est actif et accessible, ou ouvrez Machines pour voir l’état de la connexion.",
            ja: "GOAT Desktop が起動していて接続できることを確認するか、「マシン」で接続状態を確認してください。",
            ko: "GOAT Desktop이 켜져 있고 연결할 수 있는지 확인하거나, 기기 화면에서 연결 상태를 확인해 주세요.",
            ptBR: "Verifique se o GOAT Desktop está ativo e acessível, ou abra Máquinas para ver o status da conexão.",
            ru: "Убедитесь, что GOAT Desktop запущен и доступен, или откройте «Компьютеры», чтобы проверить состояние подключения.",
            zh: "请确认 GOAT Desktop 处于唤醒状态且可以访问，或打开“设备”查看连接状态。"
        )
    }

    static func unavailableWhileOffline(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Unavailable while \(name) is offline",
            de: "Nicht verfügbar, solange \(name) offline ist",
            es: "No disponible mientras \(name) está sin conexión",
            fr: "Indisponible tant que \(name) est hors ligne",
            ja: "\(name)がオフラインのため利用できません",
            ko: "\(name)이(가) 오프라인이라 사용할 수 없어요",
            ptBR: "Indisponível enquanto \(name) está offline",
            ru: "Недоступно, пока \(name) не в сети",
            zh: "\(name) 离线时无法使用"
        )
    }

    static func itsComputer(_ l: Locale) -> String {
        text(
            l,
            en: "its computer",
            de: "der zugehörige Computer",
            es: "su equipo",
            fr: "sa machine",
            ja: "このボットのマシン",
            ko: "해당 컴퓨터",
            ptBR: "o computador dele",
            ru: "его компьютер",
            zh: "其所在设备"
        )
    }

    static func pairedMachineOffline(_ l: Locale) -> String {
        text(
            l,
            en: "Paired machine is offline",
            de: "Gekoppelter Computer ist offline",
            es: "El equipo emparejado está sin conexión",
            fr: "La machine appairée est hors ligne",
            ja: "ペアリング済みのマシンはオフラインです",
            ko: "페어링된 컴퓨터가 오프라인이에요",
            ptBR: "A máquina pareada está offline",
            ru: "Сопряжённый компьютер не в сети",
            zh: "已配对的设备处于离线状态"
        )
    }

    static func unavailableUntilConnects(_ l: Locale) -> String {
        text(
            l,
            en: "Unavailable until a computer with GOAT Bot connects",
            de: "Erst verfügbar, wenn sich ein Computer mit GOAT Bot verbindet",
            es: "No disponible hasta que se conecte un equipo con GOAT Bot",
            fr: "Indisponible tant qu’une machine avec GOAT Bot n’est pas connectée",
            ja: "GOAT Bot があるマシンが接続されるまで利用できません",
            ko: "GOAT Bot이 있는 컴퓨터가 연결되면 사용할 수 있어요",
            ptBR: "Indisponível até que um computador com GOAT Bot se conecte",
            ru: "Недоступно, пока не подключится компьютер с GOAT Bot",
            zh: "装有 GOAT Bot 的设备连接后才能使用"
        )
    }

    static func pairTitle(_ l: Locale) -> String {
        text(
            l,
            en: "Pair your GOAT machine",
            de: "Deinen GOAT-Computer koppeln",
            es: "Empareja tu equipo GOAT",
            fr: "Appairez votre machine GOAT",
            ja: "GOAT マシンをペアリング",
            ko: "GOAT 컴퓨터 페어링",
            ptBR: "Pareie sua máquina GOAT",
            ru: "Выполните сопряжение с компьютером GOAT",
            zh: "配对你的 GOAT 设备"
        )
    }

    static func pairSubtitle(_ l: Locale) -> String {
        text(
            l,
            en: "Connect with a QR code and 6-digit verification",
            de: "Mit QR-Code und 6-stelliger Bestätigung verbinden",
            es: "Conéctate con un código QR y una verificación de 6 dígitos",
            fr: "Connexion par code QR et vérification à 6 chiffres",
            ja: "QRコードと6桁の確認コードで接続",
            ko: "QR 코드와 6자리 인증으로 연결해요",
            ptBR: "Conecte com um código QR e uma verificação de 6 dígitos",
            ru: "Подключение по QR-коду с 6-значным подтверждением",
            zh: "通过二维码和 6 位验证码连接"
        )
    }

    static func pairInstructions(_ l: Locale) -> String {
        text(
            l,
            en: "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code to manage bots, threads, and approvals from your phone.",
            de: "Öffne in GOAT Desktop Einstellungen › Maschinen › Geräte, die sich verbinden können › Gerät koppeln und scanne dann den QR-Code, um Bots, Threads und Freigaben vom Telefon aus zu verwalten.",
            es: "En GOAT Desktop, abre Ajustes › Equipos › Dispositivos que pueden conectarse › Emparejar un dispositivo y escanea el código QR para gestionar bots, hilos y aprobaciones desde tu teléfono.",
            fr: "Dans GOAT Desktop, ouvrez Paramètres › Machines › Appareils pouvant se connecter › Appairer un appareil, puis scannez le code QR pour gérer les bots, les fils et les approbations depuis votre téléphone.",
            ja: "GOAT Desktop で 設定 › マシン › 接続できるデバイス › デバイスをペアリング を開き、QRコードをスキャンすると、スマートフォンからボット、スレッド、承認を管理できます。",
            ko: "GOAT Desktop에서 설정 › 기기 › 연결 가능한 기기 › 기기 연결을 연 다음 QR 코드를 스캔하면 휴대전화에서 봇, 스레드, 승인을 관리할 수 있어요.",
            ptBR: "No GOAT Desktop, abra Configurações › Máquinas › Dispositivos que podem se conectar › Parear um dispositivo e escaneie o código QR para gerenciar bots, conversas e aprovações pelo celular.",
            ru: "В GOAT Desktop откройте Настройки › Компьютеры › Устройства, которые могут подключаться › Выполнить сопряжение устройства и отсканируйте QR-код, чтобы управлять ботами, тредами и подтверждениями с телефона.",
            zh: "在 GOAT Desktop 中打开 设置 › 设备 › 可连接的设备 › 配对设备，然后扫描二维码，即可在手机上管理机器人、线程和审批。"
        )
    }

    static func scanPairingCode(_ l: Locale) -> String {
        text(
            l,
            en: "Scan pairing QR code",
            de: "Kopplungs-QR-Code scannen",
            es: "Escanear el código QR de emparejamiento",
            fr: "Scanner le code QR d’appairage",
            ja: "ペアリング用QRコードをスキャン",
            ko: "페어링 QR 코드 스캔",
            ptBR: "Escanear o código QR de pareamento",
            ru: "Сканировать QR-код сопряжения",
            zh: "扫描配对二维码"
        )
    }

    static func botOwnConversation(_ l: Locale) -> String {
        text(
            l,
            en: "The bot gets its own conversation.",
            de: "Der Bot bekommt eine eigene Unterhaltung.",
            es: "El bot tiene su propia conversación.",
            fr: "Le bot dispose de sa propre conversation.",
            ja: "ボットには専用の会話が用意されます。",
            ko: "봇은 자체 대화를 갖게 돼요.",
            ptBR: "O bot ganha a própria conversa.",
            ru: "У бота будет собственный разговор.",
            zh: "机器人会有自己的对话。"
        )
    }

    static func botName(_ l: Locale) -> String {
        text(
            l,
            en: "Name",
            de: "Name",
            es: "Nombre",
            fr: "Nom",
            ja: "名前",
            ko: "이름",
            ptBR: "Nome",
            ru: "Имя",
            zh: "名称"
        )
    }

    static func botNeedsName(_ l: Locale) -> String {
        text(
            l,
            en: "The bot needs a name.",
            de: "Der Bot braucht einen Namen.",
            es: "El bot necesita un nombre.",
            fr: "Le bot a besoin d’un nom.",
            ja: "ボットには名前が必要です。",
            ko: "봇 이름을 입력해 주세요.",
            ptBR: "O bot precisa de um nome.",
            ru: "Боту нужно имя.",
            zh: "请为机器人命名。"
        )
    }

    static func moreOptions(_ l: Locale) -> String {
        text(
            l,
            en: "More",
            de: "Mehr",
            es: "Más",
            fr: "Plus",
            ja: "詳細",
            ko: "더보기",
            ptBR: "Mais",
            ru: "Ещё",
            zh: "更多"
        )
    }

    static func purpose(_ l: Locale) -> String {
        text(
            l,
            en: "Purpose",
            de: "Zweck",
            es: "Propósito",
            fr: "Objectif",
            ja: "目的",
            ko: "용도",
            ptBR: "Finalidade",
            ru: "Назначение",
            zh: "用途"
        )
    }

    static func purposePrompt(_ l: Locale) -> String {
        text(
            l,
            en: "What should this bot help with?",
            de: "Wobei soll dieser Bot helfen?",
            es: "¿En qué debe ayudar este bot?",
            fr: "En quoi ce bot doit-il aider ?",
            ja: "このボットは何を手伝いますか？",
            ko: "이 봇이 무엇을 도와주면 좋을까요?",
            ptBR: "Em que este bot deve ajudar?",
            ru: "С чем должен помогать этот бот?",
            zh: "这个机器人要帮忙做什么？"
        )
    }

    static func shuffle(_ l: Locale) -> String {
        text(
            l,
            en: "Shuffle",
            de: "Mischen",
            es: "Aleatorio",
            fr: "Mélanger",
            ja: "シャッフル",
            ko: "섞기",
            ptBR: "Embaralhar",
            ru: "Перемешать",
            zh: "随机"
        )
    }

    static func chooseMachine(_ l: Locale) -> String {
        text(
            l,
            en: "Choose machine",
            de: "Computer auswählen",
            es: "Elegir equipo",
            fr: "Choisir une machine",
            ja: "マシンを選択",
            ko: "컴퓨터 선택",
            ptBR: "Escolher máquina",
            ru: "Выбрать компьютер",
            zh: "选择设备"
        )
    }

    static func runsOn(_ l: Locale) -> String {
        text(
            l,
            en: "Runs on",
            de: "Läuft auf",
            es: "Se ejecuta en",
            fr: "S’exécute sur",
            ja: "実行先",
            ko: "실행 위치",
            ptBR: "Executa em",
            ru: "Где запускается",
            zh: "运行于"
        )
    }

    static func hub(_ l: Locale) -> String {
        text(
            l,
            en: "Hub",
            de: "Hub",
            es: "Hub",
            fr: "Hub",
            ja: "ハブ",
            ko: "허브",
            ptBR: "Hub",
            ru: "Хаб",
            zh: "中心"
        )
    }

    static func create(_ l: Locale) -> String {
        text(
            l,
            en: "Create",
            de: "Erstellen",
            es: "Crear",
            fr: "Créer",
            ja: "作成",
            ko: "만들기",
            ptBR: "Criar",
            ru: "Создать",
            zh: "创建"
        )
    }

    static func creating(_ l: Locale) -> String {
        text(
            l,
            en: "Creating…",
            de: "Wird erstellt…",
            es: "Creando…",
            fr: "Création…",
            ja: "作成中…",
            ko: "만드는 중…",
            ptBR: "Criando…",
            ru: "Создание…",
            zh: "正在创建…"
        )
    }

    static func thisComputer(_ l: Locale) -> String {
        text(
            l,
            en: "this computer",
            de: "diesem Computer",
            es: "este equipo",
            fr: "cette machine",
            ja: "このマシン",
            ko: "이 컴퓨터",
            ptBR: "este computador",
            ru: "этом компьютере",
            zh: "此设备"
        )
    }

    static func botsCreatedFromComputer(_ name: String, _ l: Locale) -> String {
        text(
            l,
            en: "Bots on \(name) are created from a computer, or pair this phone with it.",
            de: "Bots auf \(name) werden an einem Computer erstellt. Alternativ kopple dieses Telefon damit.",
            es: "Los bots de \(name) se crean desde un ordenador, o empareja este teléfono con ese equipo.",
            fr: "Les bots sur \(name) se créent depuis un ordinateur, ou appairez ce téléphone avec cette machine.",
            ja: "\(name)のボットはコンピュータから作成するか、このスマートフォンをペアリングしてください。",
            ko: "\(name)의 봇은 컴퓨터에서 만들거나 이 기기와 페어링해야 합니다.",
            ptBR: "Os bots em \(name) são criados em um computador, ou pareie este celular com ele.",
            ru: "Боты на \(name) создаются с компьютера. Или выполните сопряжение этого телефона с ним.",
            zh: "\(name) 上的机器人需在电脑上创建，或将此手机与其配对。"
        )
    }

    /// VoiceOver name of a face shape. An id this list does not know keeps the preset's own label.
    static func faceShape(_ id: String, fallback: String, _ l: Locale) -> String {
        switch id {
        case "round":
            return text(l, en: "Round", de: "Rund", es: "Redondo", fr: "Rond", ja: "丸", ko: "원형", ptBR: "Redondo", ru: "Круг", zh: "圆形")
        case "squircle":
            return text(l, en: "Squircle", de: "Abgerundetes Quadrat", es: "Cuadrado redondeado", fr: "Carré arrondi", ja: "角丸四角", ko: "둥근 사각형", ptBR: "Quadrado arredondado", ru: "Скруглённый квадрат", zh: "圆角方形")
        case "bean":
            return text(l, en: "Bean", de: "Bohne", es: "Alubia", fr: "Haricot", ja: "豆形", ko: "콩 모양", ptBR: "Feijão", ru: "Фасоль", zh: "豆形")
        case "pebble":
            return text(l, en: "Pebble", de: "Kiesel", es: "Guijarro", fr: "Galet", ja: "小石", ko: "조약돌", ptBR: "Seixo", ru: "Галька", zh: "鹅卵石形")
        case "hex":
            return text(l, en: "Hex", de: "Sechseck", es: "Hexágono", fr: "Hexagone", ja: "六角形", ko: "육각형", ptBR: "Hexágono", ru: "Шестиугольник", zh: "六边形")
        case "tri":
            return text(l, en: "Triangle", de: "Dreieck", es: "Triángulo", fr: "Triangle", ja: "三角形", ko: "삼각형", ptBR: "Triângulo", ru: "Треугольник", zh: "三角形")
        case "cloud":
            return text(l, en: "Cloud", de: "Wolke", es: "Nube", fr: "Nuage", ja: "雲", ko: "구름", ptBR: "Nuvem", ru: "Облако", zh: "云朵")
        case "flower":
            return text(l, en: "Flower", de: "Blume", es: "Flor", fr: "Fleur", ja: "花", ko: "꽃", ptBR: "Flor", ru: "Цветок", zh: "花朵")
        case "drop":
            return text(l, en: "Drop", de: "Tropfen", es: "Gota", fr: "Goutte", ja: "しずく", ko: "물방울", ptBR: "Gota", ru: "Капля", zh: "水滴")
        case "diamond":
            return text(l, en: "Diamond", de: "Raute", es: "Rombo", fr: "Losange", ja: "ひし形", ko: "마름모", ptBR: "Losango", ru: "Ромб", zh: "菱形")
        case "shield":
            return text(l, en: "Shield", de: "Schild", es: "Escudo", fr: "Bouclier", ja: "盾", ko: "방패", ptBR: "Escudo", ru: "Щит", zh: "盾形")
        case "tall":
            return text(l, en: "Tall", de: "Hoch", es: "Alto", fr: "Allongé", ja: "縦長", ko: "긴 모양", ptBR: "Alto", ru: "Высокая", zh: "长条形")
        case "cat":
            return text(l, en: "Cat", de: "Katze", es: "Gato", fr: "Chat", ja: "猫", ko: "고양이", ptBR: "Gato", ru: "Кошка", zh: "猫")
        case "star":
            return text(l, en: "Star", de: "Stern", es: "Estrella", fr: "Étoile", ja: "星", ko: "별", ptBR: "Estrela", ru: "Звезда", zh: "星形")
        case "clover":
            return text(l, en: "Clover", de: "Klee", es: "Trébol", fr: "Trèfle", ja: "クローバー", ko: "클로버", ptBR: "Trevo", ru: "Клевер", zh: "四叶草")
        case "ghost":
            return text(l, en: "Ghost", de: "Geist", es: "Fantasma", fr: "Fantôme", ja: "おばけ", ko: "유령", ptBR: "Fantasma", ru: "Привидение", zh: "幽灵")
        default:
            return fallback
        }
    }

    /// Why a Hub cannot take a new bot. English and Korean come from BotHubCreationTarget.blockNotice(locale:).
    static func hubBlockNotice(_ target: BotHubCreationTarget, _ l: Locale) -> String? {
        guard let base = target.blockNotice(locale: l) else { return nil }
        func named(_ name: String, or fallback: String) -> String {
            let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? fallback : trimmed
        }
        switch target {
        case .standalone, .direct:
            return base
        case .waiting:
            return text(
                l, en: base, de: "Dein Standardcomputer wird gesucht…", es: "Buscando tu equipo predeterminado…",
                fr: "Recherche de votre machine par défaut…", ja: "デフォルトのマシンを検索しています…", ko: base,
                ptBR: "Procurando sua máquina padrão…", ru: "Поиск компьютера по умолчанию…", zh: "正在查找你的默认设备…"
            )
        case .offline(let name):
            func host(_ fallback: String) -> String { named(name, or: fallback) }
            return text(
                l, en: base, de: "\(host("Der Hub-Computer")) ist offline.", es: "\(host("El equipo Hub")) está sin conexión.",
                fr: "\(host("La machine Hub")) est hors ligne.", ja: "\(host("ハブのマシン"))はオフラインです。", ko: base,
                ptBR: "\(host("A máquina Hub")) está offline.", ru: "\(host("Компьютер хаба")) не в сети.",
                zh: "\(host("中心设备"))处于离线状态。"
            )
        case .unpaired(let name):
            return botsCreatedFromComputer(named(name, or: thisComputer(l)), l)
        }
    }
}
