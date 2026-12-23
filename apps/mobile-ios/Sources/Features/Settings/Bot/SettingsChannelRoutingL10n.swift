import Foundation

enum SettingsChannelRoutingL10n {
    static func channelPickerTitle(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Choose a channel", de: "Kanal auswählen", es: "Elegir un canal", fr: "Choisir un canal", ja: "チャンネルを選択", ko: "채널 선택", ptBR: "Escolher um canal", ru: "Выберите канал", zh: "选择频道")
    }

    static func botPickerTitle(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Choose a bot", de: "Bot auswählen", es: "Elegir un bot", fr: "Choisir un bot", ja: "ボットを選択", ko: "봇 선택", ptBR: "Escolher um bot", ru: "Выберите бота", zh: "选择机器人")
    }

    static func searchPlaceholder(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Search by name or ID", de: "Nach Name oder ID suchen", es: "Buscar por nombre o ID", fr: "Rechercher par nom ou ID", ja: "名前または ID で検索", ko: "이름 또는 ID로 검색", ptBR: "Buscar por nome ou ID", ru: "Поиск по имени или ID", zh: "按名称或 ID 搜索")
    }

    static func typedIDPlaceholder(_ locale: Locale, bot: Bool) -> String {
        if bot {
            return BotL10n.text(locale, en: "Bot ID", de: "Bot-ID", es: "ID del bot", fr: "ID du bot", ja: "ボット ID", ko: "봇 ID", ptBR: "ID do bot", ru: "ID бота", zh: "机器人 ID")
        }
        return BotL10n.text(locale, en: "Channel or chat ID", de: "Kanal- oder Chat-ID", es: "ID de canal o chat", fr: "ID du canal ou du chat", ja: "チャンネルまたはチャット ID", ko: "채널 또는 채팅 ID", ptBR: "ID do canal ou chat", ru: "ID канала или чата", zh: "频道或聊天 ID")
    }

    static func useTypedID(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Use this ID", de: "Diese ID verwenden", es: "Usar este ID", fr: "Utiliser cet ID", ja: "この ID を使う", ko: "이 ID 사용", ptBR: "Usar este ID", ru: "Использовать этот ID", zh: "使用此 ID")
    }

    static func loading(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Loading choices…", de: "Auswahl wird geladen…", es: "Cargando opciones…", fr: "Chargement des choix…", ja: "選択肢を読み込み中…", ko: "선택 항목을 불러오는 중…", ptBR: "Carregando opções…", ru: "Загрузка вариантов…", zh: "正在加载选项…")
    }

    static func empty(_ locale: Locale, bot: Bool) -> String {
        if bot {
            return BotL10n.text(locale, en: "No bots match this search. You can enter a bot ID below.", de: "Keine Bots passen zu dieser Suche. Sie können unten eine Bot-ID eingeben.", es: "Ningún bot coincide con la búsqueda. Puedes introducir un ID abajo.", fr: "Aucun bot ne correspond à la recherche. Vous pouvez saisir un ID ci-dessous.", ja: "検索に一致するボットがありません。下にボット ID を入力できます。", ko: "검색과 일치하는 봇이 없어요. 아래에 봇 ID를 입력할 수 있어요.", ptBR: "Nenhum bot corresponde à busca. Você pode inserir um ID abaixo.", ru: "Боты не найдены. Ниже можно ввести ID бота.", zh: "没有匹配的机器人。您可以在下方输入机器人 ID。")
        }
        return BotL10n.text(locale, en: "No channels match this search. You can enter an ID below.", de: "Keine Kanäle passen zu dieser Suche. Sie können unten eine ID eingeben.", es: "Ningún canal coincide con la búsqueda. Puedes introducir un ID abajo.", fr: "Aucun canal ne correspond à la recherche. Vous pouvez saisir un ID ci-dessous.", ja: "検索に一致するチャンネルがありません。下に ID を入力できます。", ko: "검색과 일치하는 채널이 없어요. 아래에 ID를 입력할 수 있어요.", ptBR: "Nenhum canal corresponde à busca. Você pode inserir um ID abaixo.", ru: "Каналы не найдены. Ниже можно ввести ID канала.", zh: "没有匹配的频道。您可以在下方输入频道 ID。")
    }

    static func retry(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Try again", de: "Erneut versuchen", es: "Intentar de nuevo", fr: "Réessayer", ja: "再試行", ko: "다시 시도", ptBR: "Tentar novamente", ru: "Повторить", zh: "重试")
    }

    static func channelListFailed(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "The computer could not load channels. Enter an ID below or try again.", de: "Der Computer konnte keine Kanäle laden. Geben Sie unten eine ID ein oder versuchen Sie es erneut.", es: "El ordenador no pudo cargar los canales. Introduce un ID abajo o inténtalo de nuevo.", fr: "L’ordinateur n’a pas pu charger les canaux. Saisissez un ID ci-dessous ou réessayez.", ja: "コンピュータがチャンネルを読み込めませんでした。下に ID を入力するか、再試行してください。", ko: "컴퓨터에서 채널을 불러오지 못했어요. 아래에 ID를 입력하거나 다시 시도하세요.", ptBR: "O computador não conseguiu carregar os canais. Insira um ID abaixo ou tente novamente.", ru: "Компьютер не смог загрузить каналы. Введите ID ниже или повторите попытку.", zh: "电脑无法加载频道。请在下方输入 ID 或重试。")
    }

    static func botListFailed(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "The computer could not load bot names. Enter a bot ID below or try again.", de: "Der Computer konnte keine Bot-Namen laden. Geben Sie unten eine Bot-ID ein oder versuchen Sie es erneut.", es: "El ordenador no pudo cargar los nombres de los bots. Introduce un ID abajo o inténtalo de nuevo.", fr: "L’ordinateur n’a pas pu charger les noms des bots. Saisissez un ID ci-dessous ou réessayez.", ja: "コンピュータがボット名を読み込めませんでした。下にボット ID を入力するか、再試行してください。", ko: "컴퓨터에서 봇 이름을 불러오지 못했어요. 아래에 봇 ID를 입력하거나 다시 시도하세요.", ptBR: "O computador não conseguiu carregar os nomes dos bots. Insira um ID abaixo ou tente novamente.", ru: "Компьютер не смог загрузить имена ботов. Введите ID бота ниже или повторите попытку.", zh: "电脑无法加载机器人名称。请在下方输入机器人 ID 或重试。")
    }
}
