import Foundation

/// The words of Demo Mode and of the first launch without a computer, in the nine languages of the app. They live here and
/// not in `Localizable.xcstrings`, so the catalog has one owner per build. Each case is one catalog entry if the table is
/// moved there later.
public enum DemoModeText: String, CaseIterable, Sendable {
    case whatGoatDoes
    case getGoat
    case pairTitle
    case pairDetail
    case pairBeforeTask
    case pairForNotes
    case explore
    case exploreHint
    case pill
    case pillHint
    case exitTitle
    case exitDetail
    case sampleReply
    case startFailed
    case restoreFailed

    /// The languages every case must have, by the code the catalog uses.
    static let languages = ["en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"]

    public func string(_ locale: Locale = GoatL10n.activeLocale) -> String {
        translations[Self.language(for: locale)] ?? translations["en"] ?? rawValue
    }

    /// Portuguese has one table for all regions, as the catalog does. A language without a table reads English.
    static func language(for locale: Locale) -> String {
        let code = locale.language.languageCode?.identifier ?? "en"
        if code == "pt" { return "pt-BR" }
        return languages.contains(code) ? code : "en"
    }

    var translations: [String: String] {
        switch self {
        case .startFailed:
            [
                "en": "The demo could not start. Check that this device has free storage, then try again.",
                "ko": "데모를 시작하지 못했어요. 기기의 저장 공간을 확인한 뒤 다시 시도하세요.",
                "ja": "デモを開始できませんでした。デバイスの空き容量を確認して、もう一度お試しください。",
                "zh": "无法启动演示。请确认此设备有可用存储空间，然后重试。",
                "de": "Die Demo konnte nicht gestartet werden. Prüfe den freien Speicher auf diesem Gerät und versuche es erneut.",
                "es": "No se pudo iniciar la demo. Comprueba que el dispositivo tenga espacio libre e inténtalo de nuevo.",
                "fr": "La démo n’a pas pu démarrer. Vérifiez l’espace libre de cet appareil, puis réessayez.",
                "pt-BR": "Não foi possível iniciar a demonstração. Verifique se há espaço livre no dispositivo e tente novamente.",
                "ru": "Не удалось запустить демо. Проверьте, есть ли на устройстве свободное место, и попробуйте снова.",
            ]
        case .restoreFailed:
            [
                "en": "The demo could not be closed yet. Your own data is safe. Try again.",
                "ko": "아직 데모를 끝내지 못했어요. 내 데이터는 안전하게 보관되어 있어요. 다시 시도하세요.",
                "ja": "デモをまだ終了できていません。ご自身のデータは安全です。もう一度お試しください。",
                "zh": "演示尚未关闭。你自己的数据是安全的。请重试。",
                "de": "Die Demo konnte noch nicht beendet werden. Deine eigenen Daten sind sicher. Versuche es erneut.",
                "es": "Aún no se pudo cerrar la demo. Tus datos están a salvo. Inténtalo de nuevo.",
                "fr": "La démo n’a pas encore pu être fermée. Vos données sont en sécurité. Réessayez.",
                "pt-BR": "Ainda não foi possível fechar a demonstração. Seus dados estão seguros. Tente novamente.",
                "ru": "Демо пока не удалось закрыть. Ваши данные в безопасности. Попробуйте снова.",
            ]
        case .whatGoatDoes:
            [
                "en": "GOAT2 controls coding agents on your own Mac, Windows, or Linux computer.",
                "ko": "GOAT2는 내 Mac, Windows, Linux 컴퓨터에서 일하는 코딩 에이전트를 조작하는 앱이에요.",
                "ja": "GOAT2は、自分のMac、Windows、Linuxコンピュータで動くコーディングエージェントを操作するアプリです。",
                "zh": "GOAT2 用于控制在你自己的 Mac、Windows 或 Linux 电脑上运行的编程智能体。",
                "de": "GOAT2 steuert Coding-Agenten auf deinem eigenen Mac-, Windows- oder Linux-Computer.",
                "es": "GOAT2 controla agentes de programación en tu propio ordenador Mac, Windows o Linux.",
                "fr": "GOAT2 pilote des agents de code sur votre propre ordinateur Mac, Windows ou Linux.",
                "pt-BR": "O GOAT2 controla agentes de programação no seu próprio computador Mac, Windows ou Linux.",
                "ru": "GOAT2 управляет агентами для программирования на вашем компьютере с Mac, Windows или Linux.",
            ]
        case .getGoat:
            [
                "en": "Get GOAT for your computer", "ko": "컴퓨터용 GOAT 받기", "ja": "コンピュータ版GOATを入手", "zh": "获取电脑版 GOAT",
                "de": "GOAT für den Computer laden", "es": "Obtener GOAT para tu ordenador", "fr": "Obtenir GOAT pour ordinateur",
                "pt-BR": "Baixar o GOAT para computador", "ru": "Скачать GOAT для компьютера",
            ]
        case .pairTitle:
            [
                "en": "Pair your computer", "ko": "컴퓨터 연결", "ja": "コンピュータをペアリング", "zh": "配对你的电脑",
                "de": "Kopple deinen Computer", "es": "Vincula tu ordenador", "fr": "Associez votre ordinateur",
                "pt-BR": "Pareie seu computador", "ru": "Подключите компьютер",
            ]
        case .pairDetail:
            [
                "en": "GOAT2 controls coding agents on your own Mac, Windows, or Linux computer. Scan the QR code in GOAT on that computer.",
                "ko": "GOAT2는 내 Mac, Windows, Linux 컴퓨터의 코딩 에이전트를 조작해요. 컴퓨터의 GOAT에 표시된 QR 코드를 스캔하세요.",
                "ja": "GOAT2は自分のMac、Windows、Linuxコンピュータのコーディングエージェントを操作します。コンピュータのGOATに表示されるQRコードをスキャンしてください。",
                "zh": "GOAT2 用于控制你自己的 Mac、Windows 或 Linux 电脑上的编程智能体。请扫描该电脑上 GOAT 显示的二维码。",
                "de": "GOAT2 steuert Coding-Agenten auf deinem eigenen Mac-, Windows- oder Linux-Computer. Scanne den QR-Code in GOAT auf diesem Computer.",
                "es": "GOAT2 controla agentes de programación en tu propio ordenador Mac, Windows o Linux. Escanea el código QR de GOAT en ese ordenador.",
                "fr": "GOAT2 pilote des agents de code sur votre propre ordinateur Mac, Windows ou Linux. Scannez le code QR affiché par GOAT sur cet ordinateur.",
                "pt-BR": "O GOAT2 controla agentes de programação no seu próprio computador Mac, Windows ou Linux. Escaneie o código QR do GOAT nesse computador.",
                "ru": "GOAT2 управляет агентами для программирования на вашем компьютере с Mac, Windows или Linux. Отсканируйте QR-код в GOAT на этом компьютере.",
            ]
        case .pairBeforeTask:
            [
                "en": "Pair your computer before creating a task.", "ko": "작업을 만들려면 먼저 컴퓨터를 연결하세요.",
                "ja": "タスクを作成する前にコンピュータをペアリングしてください。", "zh": "创建任务前请先配对你的电脑。",
                "de": "Kopple deinen Computer, bevor du eine Aufgabe erstellst.", "es": "Vincula tu ordenador antes de crear una tarea.",
                "fr": "Associez votre ordinateur avant de créer une tâche.", "pt-BR": "Pareie seu computador antes de criar uma tarefa.",
                "ru": "Подключите компьютер, прежде чем создавать задачу.",
            ]
        case .pairForNotes:
            [
                "en": "Pair your computer to read and edit notes.", "ko": "노트를 읽고 편집하려면 컴퓨터를 연결하세요.",
                "ja": "ノートを読んだり編集したりするには、コンピュータをペアリングしてください。", "zh": "配对你的电脑以阅读和编辑笔记。",
                "de": "Kopple deinen Computer, um Notizen zu lesen und zu bearbeiten.", "es": "Vincula tu ordenador para leer y editar notas.",
                "fr": "Associez votre ordinateur pour lire et modifier les notes.", "pt-BR": "Pareie seu computador para ler e editar notas.",
                "ru": "Подключите компьютер, чтобы читать и редактировать заметки.",
            ]
        case .explore:
            [
                "en": "Explore demo", "ko": "데모 둘러보기", "ja": "デモを見る", "zh": "浏览演示",
                "de": "Demo ansehen", "es": "Explorar la demo", "fr": "Découvrir la démo",
                "pt-BR": "Explorar a demonstração", "ru": "Открыть демо",
            ]
        case .exploreHint:
            [
                "en": "Look around with sample data. Nothing leaves this device.",
                "ko": "샘플 데이터로 둘러보세요. 이 기기 밖으로 나가는 정보는 없어요.",
                "ja": "サンプルデータで試せます。このデバイスの外には何も送信されません。",
                "zh": "使用示例数据浏览。任何内容都不会离开此设备。",
                "de": "Sieh dich mit Beispieldaten um. Nichts verlässt dieses Gerät.",
                "es": "Echa un vistazo con datos de ejemplo. Nada sale de este dispositivo.",
                "fr": "Parcourez l’app avec des données d’exemple. Rien ne quitte cet appareil.",
                "pt-BR": "Explore com dados de exemplo. Nada sai deste dispositivo.",
                "ru": "Осмотритесь на примере данных. Ничто не покидает это устройство.",
            ]
        case .pill:
            [
                "en": "Demo mode · Pair your computer", "ko": "데모 모드 · 컴퓨터 연결하기",
                "ja": "デモモード · コンピュータをペアリング", "zh": "演示模式 · 配对电脑",
                "de": "Demomodus · Computer koppeln", "es": "Modo demo · Vincula tu ordenador",
                "fr": "Mode démo · Associer un ordinateur", "pt-BR": "Modo demonstração · Parear computador",
                "ru": "Деморежим · Подключить компьютер",
            ]
        case .pillHint:
            [
                "en": "Leaves the demo and opens pairing", "ko": "데모를 끝내고 연결 화면을 엽니다",
                "ja": "デモを終了してペアリング画面を開きます", "zh": "退出演示并打开配对页面",
                "de": "Beendet die Demo und öffnet die Kopplung", "es": "Sale de la demo y abre la vinculación",
                "fr": "Quitte la démo et ouvre l’association", "pt-BR": "Sai da demonstração e abre o pareamento",
                "ru": "Завершает демо и открывает подключение",
            ]
        case .exitTitle:
            [
                "en": "Exit demo mode", "ko": "데모 모드 끝내기", "ja": "デモモードを終了", "zh": "退出演示模式",
                "de": "Demomodus beenden", "es": "Salir del modo demo", "fr": "Quitter le mode démo",
                "pt-BR": "Sair do modo demonstração", "ru": "Выйти из деморежима",
            ]
        case .exitDetail:
            [
                "en": "Removes the sample data and returns to pairing.",
                "ko": "샘플 데이터를 지우고 연결 화면으로 돌아갑니다.",
                "ja": "サンプルデータを削除してペアリング画面に戻ります。",
                "zh": "移除示例数据并返回配对页面。",
                "de": "Entfernt die Beispieldaten und kehrt zur Kopplung zurück.",
                "es": "Elimina los datos de ejemplo y vuelve a la vinculación.",
                "fr": "Supprime les données d’exemple et revient à l’association.",
                "pt-BR": "Remove os dados de exemplo e volta ao pareamento.",
                "ru": "Удаляет примеры данных и возвращает к подключению.",
            ]
        case .sampleReply:
            [
                "en": "This is a sample reply. Pair your computer to have an agent work on this for real.",
                "ko": "샘플 답변이에요. 컴퓨터를 연결하면 에이전트가 실제로 이 작업을 진행합니다.",
                "ja": "これはサンプルの返信です。コンピュータをペアリングすると、エージェントが実際に作業します。",
                "zh": "这是一条示例回复。配对电脑后，智能体会真正处理此任务。",
                "de": "Das ist eine Beispielantwort. Kopple deinen Computer, damit ein Agent wirklich daran arbeitet.",
                "es": "Esta es una respuesta de ejemplo. Vincula tu ordenador para que un agente trabaje de verdad en esto.",
                "fr": "Ceci est une réponse d’exemple. Associez votre ordinateur pour qu’un agent s’en occupe vraiment.",
                "pt-BR": "Esta é uma resposta de exemplo. Pareie seu computador para um agente trabalhar nisso de verdade.",
                "ru": "Это пример ответа. Подключите компьютер, чтобы агент действительно занялся этой задачей.",
            ]
        }
    }
}
