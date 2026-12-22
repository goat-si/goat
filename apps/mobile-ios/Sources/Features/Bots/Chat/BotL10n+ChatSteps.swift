import Foundation

/// Activity step labels and summaries. Counts use forms that read right for any number.
extension BotL10n {
    static func chatStepsEarlierWork(_ l: Locale) -> String {
        text(
            l, en: "Earlier work", de: "Frühere Arbeit", es: "Trabajo anterior", fr: "Travail antérieur", ja: "以前の作業",
            ko: "이전 작업", ptBR: "Trabalho anterior", ru: "Предыдущая работа", zh: "之前的工作"
        )
    }

    static func chatStepsPlusEarlier(_ summary: String, _ l: Locale) -> String {
        text(
            l, en: "\(summary), plus earlier work", de: "\(summary), plus frühere Arbeit",
            es: "\(summary), además de trabajo anterior", fr: "\(summary), plus du travail antérieur",
            ja: "\(summary)、ほか以前の作業", ko: "\(summary), 이전 작업 포함", ptBR: "\(summary), além de trabalho anterior",
            ru: "\(summary), а также предыдущая работа", zh: "\(summary)，以及之前的工作"
        )
    }

    static func chatStepsReadFiles(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Read \(count) \(count == 1 ? "file" : "files")", de: "Gelesene Dateien: \(count)",
            es: "Archivos leídos: \(count)", fr: "Fichiers lus : \(count)", ja: "読み取ったファイル: \(count)", ko: "파일 \(count)개 읽음",
            ptBR: "Arquivos lidos: \(count)", ru: "Прочитано файлов: \(count)", zh: "读取文件：\(count)"
        )
    }

    static func chatStepsEditedFiles(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Edited \(count) \(count == 1 ? "file" : "files")", de: "Bearbeitete Dateien: \(count)",
            es: "Archivos editados: \(count)", fr: "Fichiers modifiés : \(count)", ja: "編集したファイル: \(count)",
            ko: "파일 \(count)개 수정", ptBR: "Arquivos editados: \(count)", ru: "Изменено файлов: \(count)", zh: "编辑文件：\(count)"
        )
    }

    static func chatStepsRanCommands(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Ran \(count) \(count == 1 ? "command" : "commands")", de: "Ausgeführte Befehle: \(count)",
            es: "Comandos ejecutados: \(count)", fr: "Commandes exécutées : \(count)", ja: "実行したコマンド: \(count)",
            ko: "명령 \(count)개 실행", ptBR: "Comandos executados: \(count)", ru: "Выполнено команд: \(count)",
            zh: "运行命令：\(count)"
        )
    }

    static func chatStepsSearches(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Searched \(count) \(count == 1 ? "time" : "times")", de: "Suchvorgänge: \(count)",
            es: "Búsquedas: \(count)", fr: "Recherches : \(count)", ja: "検索: \(count)回", ko: "검색 \(count)회",
            ptBR: "Buscas: \(count)", ru: "Поисков: \(count)", zh: "搜索次数：\(count)"
        )
    }

    static func chatStepsWebSearches(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Searched the web\(count > 1 ? " \(count) times" : "")", de: "Websuchen: \(count)",
            es: "Búsquedas en la web: \(count)", fr: "Recherches sur le Web : \(count)", ja: "ウェブ検索: \(count)回",
            ko: "웹 검색 \(count)회", ptBR: "Buscas na web: \(count)", ru: "Поисков в интернете: \(count)",
            zh: "网页搜索次数：\(count)"
        )
    }

    static func chatStepsDelegated(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Delegated \(count) \(count == 1 ? "task" : "tasks")", de: "Delegierte Aufgaben: \(count)",
            es: "Tareas delegadas: \(count)", fr: "Tâches déléguées : \(count)", ja: "委任したタスク: \(count)",
            ko: "작업 \(count)개 위임", ptBR: "Tarefas delegadas: \(count)", ru: "Делегировано задач: \(count)",
            zh: "委派任务：\(count)"
        )
    }

    static func chatStepsCount(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "\(count) \(count == 1 ? "step" : "steps")", de: "Schritte: \(count)", es: "Pasos: \(count)",
            fr: "Étapes : \(count)", ja: "ステップ: \(count)", ko: "단계 \(count)개", ptBR: "Etapas: \(count)",
            ru: "Шагов: \(count)", zh: "步骤：\(count)"
        )
    }

    static func chatStepRead(_ path: String, _ l: Locale) -> String {
        text(
            l, en: "Read \(path)", de: "\(path) gelesen", es: "Leído: \(path)", fr: "Lecture de \(path)",
            ja: "\(path) を読み取り", ko: "\(path) 읽음", ptBR: "Leitura de \(path)", ru: "Прочитано: \(path)", zh: "读取 \(path)"
        )
    }

    static func chatStepReadFile(_ l: Locale) -> String {
        text(
            l, en: "Read file", de: "Datei gelesen", es: "Archivo leído", fr: "Fichier lu", ja: "ファイルを読み取り", ko: "파일 읽음",
            ptBR: "Arquivo lido", ru: "Файл прочитан", zh: "读取文件"
        )
    }

    static func chatStepSearchedQuoted(_ query: String, _ l: Locale) -> String {
        text(
            l, en: "Searched \"\(query)\"", de: "Nach „\(query)“ gesucht", es: "Búsqueda de «\(query)»",
            fr: "Recherche de « \(query) »", ja: "「\(query)」を検索", ko: "“\(query)” 검색", ptBR: "Busca por “\(query)”",
            ru: "Поиск «\(query)»", zh: "搜索“\(query)”"
        )
    }

    static func chatStepSearchedFiles(_ l: Locale) -> String {
        text(
            l, en: "Searched files", de: "Dateien durchsucht", es: "Búsqueda en archivos", fr: "Recherche dans les fichiers",
            ja: "ファイルを検索", ko: "파일 검색", ptBR: "Busca em arquivos", ru: "Поиск по файлам", zh: "搜索文件"
        )
    }

    static func chatStepRan(_ command: String, _ l: Locale) -> String {
        text(
            l, en: "Ran \(command)", de: "\(command) ausgeführt", es: "Ejecutado: \(command)", fr: "Exécution de \(command)",
            ja: "\(command) を実行", ko: "\(command) 실행", ptBR: "Execução de \(command)", ru: "Выполнено: \(command)",
            zh: "运行 \(command)"
        )
    }

    static func chatStepRanCommand(_ l: Locale) -> String {
        text(
            l, en: "Ran command", de: "Befehl ausgeführt", es: "Comando ejecutado", fr: "Commande exécutée", ja: "コマンドを実行",
            ko: "명령 실행", ptBR: "Comando executado", ru: "Команда выполнена", zh: "运行命令"
        )
    }

    static func chatStepEdited(_ path: String, _ l: Locale) -> String {
        text(
            l, en: "Edited \(path)", de: "\(path) bearbeitet", es: "Editado: \(path)", fr: "Modification de \(path)",
            ja: "\(path) を編集", ko: "\(path) 수정", ptBR: "Edição de \(path)", ru: "Изменено: \(path)", zh: "编辑 \(path)"
        )
    }

    static func chatStepEditedFile(_ l: Locale) -> String {
        text(
            l, en: "Edited file", de: "Datei bearbeitet", es: "Archivo editado", fr: "Fichier modifié", ja: "ファイルを編集",
            ko: "파일 수정", ptBR: "Arquivo editado", ru: "Файл изменён", zh: "编辑文件"
        )
    }

    static func chatStepSearched(_ query: String, _ l: Locale) -> String {
        text(
            l, en: "Searched \(query)", de: "Nach \(query) gesucht", es: "Búsqueda: \(query)", fr: "Recherche : \(query)",
            ja: "\(query) を検索", ko: "\(query) 검색", ptBR: "Busca: \(query)", ru: "Поиск: \(query)", zh: "搜索 \(query)"
        )
    }

    static func chatStepSearchedWebFor(_ query: String, _ l: Locale) -> String {
        text(
            l, en: "Searched web: \(query)", de: "Websuche: \(query)", es: "Búsqueda web: \(query)",
            fr: "Recherche Web : \(query)", ja: "ウェブ検索: \(query)", ko: "웹 검색: \(query)", ptBR: "Busca na web: \(query)",
            ru: "Поиск в интернете: \(query)", zh: "网页搜索：\(query)"
        )
    }

    static func chatStepSearchedWeb(_ l: Locale) -> String {
        text(
            l, en: "Searched the web", de: "Im Web gesucht", es: "Búsqueda en la web", fr: "Recherche sur le Web",
            ja: "ウェブを検索", ko: "웹 검색", ptBR: "Busca na web", ru: "Поиск в интернете", zh: "搜索网页"
        )
    }

    static func chatStepDelegated(_ task: String, _ l: Locale) -> String {
        text(
            l, en: "Delegated \(task)", de: "\(task) delegiert", es: "Delegado: \(task)", fr: "Délégation de \(task)",
            ja: "\(task) を委任", ko: "\(task) 위임", ptBR: "Delegação de \(task)", ru: "Делегировано: \(task)", zh: "委派 \(task)"
        )
    }

    static func chatStepDelegatedSubagent(_ l: Locale) -> String {
        text(
            l, en: "Delegated subagent", de: "Subagent beauftragt", es: "Subagente delegado", fr: "Sous-agent délégué",
            ja: "サブエージェントに委任", ko: "하위 에이전트에 위임", ptBR: "Subagente delegado", ru: "Задача передана субагенту", zh: "委派子代理"
        )
    }

    static func chatStepRanTool(_ l: Locale) -> String {
        text(
            l, en: "Ran tool", de: "Werkzeug ausgeführt", es: "Herramienta ejecutada", fr: "Outil exécuté", ja: "ツールを実行",
            ko: "도구 실행", ptBR: "Ferramenta executada", ru: "Инструмент запущен", zh: "运行工具"
        )
    }

    static func chatStepsElsewhere(_ host: String, _ l: Locale) -> String {
        text(
            l, en: "Steps ran on \(host)", de: "Schritte liefen auf \(host)", es: "Pasos ejecutados en \(host)",
            fr: "Étapes exécutées sur \(host)", ja: "\(host) で実行されたステップ", ko: "\(host)에서 실행된 단계",
            ptBR: "Etapas executadas em \(host)", ru: "Шаги выполнялись на \(host)", zh: "步骤在 \(host) 上运行"
        )
    }

    static func chatStepsElsewhereUnknown(_ l: Locale) -> String {
        text(
            l, en: "Steps ran on another server", de: "Schritte liefen auf einem anderen Server",
            es: "Pasos ejecutados en otro servidor", fr: "Étapes exécutées sur un autre serveur", ja: "別のサーバーで実行されたステップ",
            ko: "다른 서버에서 실행된 단계", ptBR: "Etapas executadas em outro servidor", ru: "Шаги выполнялись на другом сервере",
            zh: "步骤在其他服务器上运行"
        )
    }

    static func chatStepsNotListed(_ l: Locale) -> String {
        text(
            l, en: "Earlier work, not listed", de: "Frühere Arbeit, nicht aufgeführt", es: "Trabajo anterior, no listado",
            fr: "Travail antérieur, non listé", ja: "以前の作業は表示していません", ko: "이전 작업은 표시되지 않음",
            ptBR: "Trabalho anterior, não listado", ru: "Предыдущая работа не показана", zh: "之前的工作未列出"
        )
    }
}
