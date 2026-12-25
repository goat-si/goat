import Foundation

/// The text of the folder browser in New thread, kept out of the shared string catalog. Every call names every language, so a
/// missing translation does not compile. Russian is here because the app offers it, and Traditional Chinese for a locale that asks for it.
enum NewTaskFolderBrowserL10n {
    private static func pick(
        _ locale: Locale?, en: String, ko: String, ja: String, zhHans: String, zhHant: String, es: String, fr: String, de: String, ptBR: String, ru: String
    ) -> String {
        let locale = locale ?? GoatL10n.activeLocale
        return switch GoatSupportedLocale.resolve(from: locale) {
        case .en: en
        case .ko: ko
        case .ja: ja
        case .zh: isTraditional(locale) ? zhHant : zhHans
        case .es: es
        case .fr: fr
        case .de: de
        case .ptBR: ptBR
        case .ru: ru
        }
    }

    private static func isTraditional(_ locale: Locale) -> Bool {
        if let script = locale.language.script?.identifier { return script == "Hant" }
        return ["TW", "HK", "MO"].contains(locale.language.region?.identifier ?? "")
    }

    static func title(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Choose a folder",
            ko: "폴더 선택",
            ja: "フォルダを選択",
            zhHans: "选择文件夹",
            zhHant: "選擇資料夾",
            es: "Elegir una carpeta",
            fr: "Choisir un dossier",
            de: "Ordner auswählen",
            ptBR: "Escolher uma pasta",
            ru: "Выберите папку"
        )
    }

    static func placeholder(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Search or type a path",
            ko: "검색하거나 경로 입력",
            ja: "検索またはパスを入力",
            zhHans: "搜索或输入路径",
            zhHant: "搜尋或輸入路徑",
            es: "Busca o escribe una ruta",
            fr: "Rechercher ou saisir un chemin",
            de: "Suchen oder Pfad eingeben",
            ptBR: "Busque ou digite um caminho",
            ru: "Поиск или путь"
        )
    }

    static func clear(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Clear text",
            ko: "입력 지우기",
            ja: "入力を消去",
            zhHans: "清除文本",
            zhHant: "清除文字",
            es: "Borrar texto",
            fr: "Effacer le texte",
            de: "Text löschen",
            ptBR: "Limpar texto",
            ru: "Очистить текст"
        )
    }

    static func cancel(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Cancel",
            ko: "취소",
            ja: "キャンセル",
            zhHans: "取消",
            zhHant: "取消",
            es: "Cancelar",
            fr: "Annuler",
            de: "Abbrechen",
            ptBR: "Cancelar",
            ru: "Отмена"
        )
    }

    static func startHere(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Start here",
            ko: "여기서 시작",
            ja: "ここで開始",
            zhHans: "在此开始",
            zhHant: "在此開始",
            es: "Empezar aquí",
            fr: "Commencer ici",
            de: "Hier starten",
            ptBR: "Começar aqui",
            ru: "Начать здесь"
        )
    }

    static func editPath(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Edit path",
            ko: "경로 편집",
            ja: "パスを編集",
            zhHans: "编辑路径",
            zhHant: "編輯路徑",
            es: "Editar ruta",
            fr: "Modifier le chemin",
            de: "Pfad bearbeiten",
            ptBR: "Editar caminho",
            ru: "Изменить путь"
        )
    }

    static func home(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Home folder",
            ko: "홈 폴더",
            ja: "ホームフォルダ",
            zhHans: "主文件夹",
            zhHant: "個人資料夾",
            es: "Carpeta de inicio",
            fr: "Dossier de départ",
            de: "Benutzerordner",
            ptBR: "Pasta pessoal",
            ru: "Домашняя папка"
        )
    }

    static func parentFolder(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Parent folder",
            ko: "상위 폴더",
            ja: "親フォルダ",
            zhHans: "上级文件夹",
            zhHant: "上層資料夾",
            es: "Carpeta superior",
            fr: "Dossier parent",
            de: "Übergeordneter Ordner",
            ptBR: "Pasta superior",
            ru: "Родительская папка"
        )
    }

    static func newFolder(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "New folder",
            ko: "새 폴더",
            ja: "新規フォルダ",
            zhHans: "新建文件夹",
            zhHant: "新增資料夾",
            es: "Nueva carpeta",
            fr: "Nouveau dossier",
            de: "Neuer Ordner",
            ptBR: "Nova pasta",
            ru: "Новая папка"
        )
    }

    static func newFolderIn(_ folder: String, locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "It is created in \(folder).",
            ko: "\(folder)에 만들어요.",
            ja: "\(folder) に作成します。",
            zhHans: "将在 \(folder) 中创建。",
            zhHant: "將建立在 \(folder) 中。",
            es: "Se creará en \(folder).",
            fr: "Il sera créé dans \(folder).",
            de: "Er wird in \(folder) erstellt.",
            ptBR: "Ela será criada em \(folder).",
            ru: "Она будет создана в \(folder)."
        )
    }

    static func folderName(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Folder name",
            ko: "폴더 이름",
            ja: "フォルダ名",
            zhHans: "文件夹名称",
            zhHant: "資料夾名稱",
            es: "Nombre de la carpeta",
            fr: "Nom du dossier",
            de: "Ordnername",
            ptBR: "Nome da pasta",
            ru: "Имя папки"
        )
    }

    static func create(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Create",
            ko: "만들기",
            ja: "作成",
            zhHans: "创建",
            zhHant: "建立",
            es: "Crear",
            fr: "Créer",
            de: "Erstellen",
            ptBR: "Criar",
            ru: "Создать"
        )
    }

    static func loading(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Loading folders",
            ko: "폴더를 불러오는 중",
            ja: "フォルダを読み込み中",
            zhHans: "正在加载文件夹",
            zhHant: "正在載入資料夾",
            es: "Cargando carpetas",
            fr: "Chargement des dossiers",
            de: "Ordner werden geladen",
            ptBR: "Carregando pastas",
            ru: "Загрузка папок"
        )
    }

    static func tryAgain(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Try again",
            ko: "다시 시도",
            ja: "再試行",
            zhHans: "重试",
            zhHant: "再試一次",
            es: "Reintentar",
            fr: "Réessayer",
            de: "Erneut versuchen",
            ptBR: "Tentar de novo",
            ru: "Повторить"
        )
    }

    static func empty(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "No folders in here",
            ko: "이 안에는 폴더가 없어요",
            ja: "この中にフォルダはありません",
            zhHans: "这里没有文件夹",
            zhHant: "這裡沒有資料夾",
            es: "No hay carpetas aquí",
            fr: "Aucun dossier ici",
            de: "Hier sind keine Ordner",
            ptBR: "Não há pastas aqui",
            ru: "Здесь нет папок"
        )
    }

    static func emptyHint(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "You can still start here.",
            ko: "그래도 여기서 시작할 수 있어요.",
            ja: "このままここで開始できます。",
            zhHans: "仍可在此开始。",
            zhHant: "仍可在此開始。",
            es: "Aun así puedes empezar aquí.",
            fr: "Vous pouvez tout de même commencer ici.",
            de: "Du kannst trotzdem hier starten.",
            ptBR: "Você ainda pode começar aqui.",
            ru: "Всё равно можно начать здесь."
        )
    }

    static func noMatch(_ name: String, locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "No folder matches “\(name)”",
            ko: "“\(name)”에 맞는 폴더가 없어요",
            ja: "「\(name)」に一致するフォルダはありません",
            zhHans: "没有与“\(name)”匹配的文件夹",
            zhHant: "沒有符合「\(name)」的資料夾",
            es: "Ninguna carpeta coincide con «\(name)»",
            fr: "Aucun dossier ne correspond à « \(name) »",
            de: "Kein Ordner passt zu „\(name)“",
            ptBR: "Nenhuma pasta corresponde a “\(name)”",
            ru: "Нет папок по запросу «\(name)»"
        )
    }

    static func noMatchHint(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Only the folder shown above is searched. Type a path such as ~/Developer to look elsewhere.",
            ko: "위에 보이는 폴더 안에서만 찾아요. 다른 곳은 ~/Developer처럼 경로를 입력해 주세요.",
            ja: "検索するのは上のフォルダの中だけです。別の場所は ~/Developer のようにパスを入力してください。",
            zhHans: "仅搜索上方显示的文件夹。要查看其他位置，请输入 ~/Developer 这样的路径。",
            zhHant: "只會搜尋上方顯示的資料夾。要查看其他位置，請輸入 ~/Developer 這類路徑。",
            es: "Solo se busca en la carpeta de arriba. Para otro lugar, escribe una ruta como ~/Developer.",
            fr: "La recherche porte seulement sur le dossier ci-dessus. Pour chercher ailleurs, saisissez un chemin comme ~/Developer.",
            de: "Gesucht wird nur im oben gezeigten Ordner. Gib für andere Orte einen Pfad wie ~/Developer ein.",
            ptBR: "A busca é feita só na pasta acima. Para outro lugar, digite um caminho como ~/Developer.",
            ru: "Поиск идёт только в папке, показанной выше. Для другого места введите путь, например ~/Developer."
        )
    }

    static func missing(_ path: String, locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "“\(path)” does not exist on this computer.",
            ko: "이 컴퓨터에 “\(path)” 폴더가 없어요.",
            ja: "このコンピュータに「\(path)」はありません。",
            zhHans: "此电脑上不存在“\(path)”。",
            zhHant: "這部電腦上沒有「\(path)」。",
            es: "«\(path)» no existe en este ordenador.",
            fr: "« \(path) » n’existe pas sur cet ordinateur.",
            de: "„\(path)“ gibt es auf diesem Computer nicht.",
            ptBR: "“\(path)” não existe neste computador.",
            ru: "На этом компьютере нет «\(path)»."
        )
    }

    static func unreadable(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "This folder could not be opened.",
            ko: "이 폴더를 열지 못했어요.",
            ja: "このフォルダを開けませんでした。",
            zhHans: "无法打开此文件夹。",
            zhHant: "無法開啟這個資料夾。",
            es: "No se pudo abrir esta carpeta.",
            fr: "Impossible d’ouvrir ce dossier.",
            de: "Dieser Ordner konnte nicht geöffnet werden.",
            ptBR: "Não foi possível abrir esta pasta.",
            ru: "Не удалось открыть эту папку."
        )
    }

    static func offline(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "This computer is not connected.",
            ko: "이 컴퓨터가 연결되어 있지 않아요.",
            ja: "このコンピュータは接続されていません。",
            zhHans: "此电脑未连接。",
            zhHant: "這部電腦未連線。",
            es: "Este ordenador no está conectado.",
            fr: "Cet ordinateur n’est pas connecté.",
            de: "Dieser Computer ist nicht verbunden.",
            ptBR: "Este computador não está conectado.",
            ru: "Этот компьютер не подключён."
        )
    }

    static func notAbsolute(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "Type the full path of a folder, such as /Users/me/project.",
            ko: "/Users/me/project처럼 폴더의 전체 경로를 입력해 주세요.",
            ja: "/Users/me/project のようにフォルダのフルパスを入力してください。",
            zhHans: "请输入文件夹的完整路径，例如 /Users/me/project。",
            zhHant: "請輸入資料夾的完整路徑，例如 /Users/me/project。",
            es: "Escribe la ruta completa de una carpeta, como /Users/me/project.",
            fr: "Saisissez le chemin complet d’un dossier, par exemple /Users/me/project.",
            de: "Gib den vollständigen Pfad eines Ordners ein, zum Beispiel /Users/me/project.",
            ptBR: "Digite o caminho completo de uma pasta, como /Users/me/project.",
            ru: "Введите полный путь к папке, например /Users/me/project."
        )
    }

    static func homeUnknown(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "This phone cannot look up ~ on this computer. Use the full path, such as /Users/me/project.",
            ko: "이 컴퓨터에서는 ~ 위치를 알 수 없어요. /Users/me/project처럼 전체 경로를 써 주세요.",
            ja: "このコンピュータの ~ の場所を確認できません。/Users/me/project のようにフルパスを使ってください。",
            zhHans: "无法在此电脑上查找 ~。请使用完整路径，例如 /Users/me/project。",
            zhHant: "無法在這部電腦上查詢 ~。請使用完整路徑，例如 /Users/me/project。",
            es: "No se puede localizar ~ en este ordenador. Usa la ruta completa, como /Users/me/project.",
            fr: "Impossible de localiser ~ sur cet ordinateur. Utilisez le chemin complet, par exemple /Users/me/project.",
            de: "~ lässt sich auf diesem Computer nicht nachschlagen. Nutze den vollständigen Pfad, zum Beispiel /Users/me/project.",
            ptBR: "Não é possível localizar ~ neste computador. Use o caminho completo, como /Users/me/project.",
            ru: "Не удаётся найти ~ на этом компьютере. Укажите полный путь, например /Users/me/project."
        )
    }

    static func unlisted(_ machine: String, locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "The folders of \(machine) cannot be shown on this phone. Type the full path. It is checked when the thread starts.",
            ko: "\(machine)의 폴더는 이 휴대폰에서 볼 수 없어요. 전체 경로를 입력해 주세요. 경로는 스레드를 시작할 때 확인해요.",
            ja: "\(machine) のフォルダはこの端末に表示できません。フルパスを入力してください。パスはスレッドの開始時に確認されます。",
            zhHans: "无法在此手机上显示 \(machine) 的文件夹。请输入完整路径，启动会话时会进行检查。",
            zhHant: "無法在這支手機上顯示 \(machine) 的資料夾。請輸入完整路徑，開始對話串時會進行檢查。",
            es: "Las carpetas de \(machine) no se pueden mostrar en este teléfono. Escribe la ruta completa. Se comprueba al iniciar el hilo.",
            fr: "Les dossiers de \(machine) ne peuvent pas être affichés sur ce téléphone. Saisissez le chemin complet. Il est vérifié au démarrage du fil.",
            de: "Die Ordner von \(machine) können auf diesem Telefon nicht angezeigt werden. Gib den vollständigen Pfad ein. Er wird beim Start des Threads geprüft.",
            ptBR: "As pastas de \(machine) não podem ser mostradas neste telefone. Digite o caminho completo. Ele é verificado quando a conversa começa.",
            ru: "Папки компьютера \(machine) нельзя показать на этом телефоне. Введите полный путь. Он проверяется при запуске ветки."
        )
    }

    static func folderExists(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "A file or folder with this name already exists.",
            ko: "같은 이름의 파일이나 폴더가 이미 있어요.",
            ja: "同じ名前のファイルまたはフォルダがすでにあります。",
            zhHans: "已存在同名的文件或文件夹。",
            zhHant: "已有相同名稱的檔案或資料夾。",
            es: "Ya existe un archivo o una carpeta con este nombre.",
            fr: "Un fichier ou un dossier porte déjà ce nom.",
            de: "Eine Datei oder ein Ordner mit diesem Namen existiert bereits.",
            ptBR: "Já existe um arquivo ou uma pasta com esse nome.",
            ru: "Файл или папка с таким именем уже есть."
        )
    }

    static func invalidName(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "This name cannot be used for a folder.",
            ko: "폴더 이름으로 쓸 수 없는 이름이에요.",
            ja: "この名前はフォルダに使用できません。",
            zhHans: "此名称不能用于文件夹。",
            zhHant: "這個名稱不能用於資料夾。",
            es: "Este nombre no se puede usar para una carpeta.",
            fr: "Ce nom ne peut pas être utilisé pour un dossier.",
            de: "Dieser Name kann nicht für einen Ordner verwendet werden.",
            ptBR: "Esse nome não pode ser usado em uma pasta.",
            ru: "Это имя нельзя использовать для папки."
        )
    }

    static func protectedLocation(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "New folders cannot be created here, for example inside a Git repository.",
            ko: "Git 저장소 안처럼 새 폴더를 만들 수 없는 위치예요.",
            ja: "Git リポジトリの中など、ここには新規フォルダを作成できません。",
            zhHans: "无法在此处新建文件夹，例如 Git 仓库内。",
            zhHant: "無法在這裡新增資料夾，例如 Git 儲存庫內。",
            es: "Aquí no se pueden crear carpetas, por ejemplo dentro de un repositorio Git.",
            fr: "Impossible de créer un dossier ici, par exemple dans un dépôt Git.",
            de: "Hier können keine Ordner erstellt werden, zum Beispiel in einem Git-Repository.",
            ptBR: "Não é possível criar pastas aqui, por exemplo dentro de um repositório Git.",
            ru: "Здесь нельзя создавать папки, например внутри репозитория Git."
        )
    }

    static func permissionDenied(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "This computer does not allow new folders here.",
            ko: "이 컴퓨터에서 여기에 폴더를 만들 권한이 없어요.",
            ja: "このコンピュータではここにフォルダを作成する権限がありません。",
            zhHans: "此电脑不允许在此处新建文件夹。",
            zhHant: "這部電腦不允許在這裡新增資料夾。",
            es: "Este ordenador no permite crear carpetas aquí.",
            fr: "Cet ordinateur n’autorise pas la création de dossiers ici.",
            de: "Dieser Computer erlaubt hier keine neuen Ordner.",
            ptBR: "Este computador não permite criar pastas aqui.",
            ru: "Этот компьютер не разрешает создавать здесь папки."
        )
    }

    static func folderNotCreated(locale: Locale? = nil) -> String {
        pick(
            locale,
            en: "The folder could not be created.",
            ko: "폴더를 만들지 못했어요.",
            ja: "フォルダを作成できませんでした。",
            zhHans: "无法创建文件夹。",
            zhHant: "無法建立資料夾。",
            es: "No se pudo crear la carpeta.",
            fr: "Impossible de créer le dossier.",
            de: "Der Ordner konnte nicht erstellt werden.",
            ptBR: "Não foi possível criar a pasta.",
            ru: "Не удалось создать папку."
        )
    }
}
