import Foundation

extension BotL10n {
    static func toolsUpdateNeeded(_ locale: Locale) -> String {
        text(locale, en: "Update GOAT on this computer to manage tools.", de: "Aktualisiere GOAT auf diesem Computer, um Werkzeuge zu verwalten.", es: "Actualiza GOAT en este equipo para gestionar herramientas.", fr: "Mettez GOAT à jour sur cet ordinateur pour gérer les outils.", ja: "ツールを管理するには、このコンピューターのGOATを更新してください。", ko: "도구를 관리하려면 이 컴퓨터의 GOAT를 업데이트하세요.", ptBR: "Atualize o GOAT neste computador para gerenciar ferramentas.", ru: "Обновите GOAT на этом компьютере, чтобы управлять инструментами.", zh: "请更新此电脑上的 GOAT 以管理工具。")
    }
    static func toolsTitle(_ locale: Locale) -> String {
        text(locale, en: "Tools", de: "Werkzeuge", es: "Herramientas", fr: "Outils", ja: "ツール", ko: "도구", ptBR: "Ferramentas", ru: "Инструменты", zh: "工具")
    }
    static func skillsTitle(_ locale: Locale) -> String {
        text(locale, en: "Skills", de: "Skills", es: "Habilidades", fr: "Compétences", ja: "スキル", ko: "스킬", ptBR: "Habilidades", ru: "Навыки", zh: "技能")
    }
    static func toolSelection(_ selection: SettingsBotToolSelection, locale: Locale) -> String {
        switch selection {
        case .all:
            text(locale, en: "All", de: "Alle", es: "Todos", fr: "Tous", ja: "すべて", ko: "모두", ptBR: "Todos", ru: "Все", zh: "全部")
        case .names(let names):
            names.isEmpty ? text(locale, en: "None", de: "Keine", es: "Ninguno", fr: "Aucun", ja: "なし", ko: "없음", ptBR: "Nenhum", ru: "Нет", zh: "无") : names.joined(separator: ", ")
        case .except(let names):
            text(locale, en: "All except", de: "Alle außer", es: "Todos excepto", fr: "Tous sauf", ja: "除外", ko: "제외", ptBR: "Todos exceto", ru: "Все кроме", zh: "全部，除了") + ": " + names.joined(separator: ", ")
        case .unknown:
            text(locale, en: "Unknown selection", de: "Unbekannte Auswahl", es: "Selección desconocida", fr: "Sélection inconnue", ja: "不明な選択", ko: "알 수 없는 선택", ptBR: "Seleção desconhecida", ru: "Неизвестный выбор", zh: "未知选择")
        }
    }
    static func toolsUnknownForm(_ locale: Locale) -> String {
        text(locale, en: "Set in a form this app does not know. Change it on your computer.",
             de: "In einer Form festgelegt, die diese App nicht kennt. Ändere sie an deinem Computer.",
             es: "Está definido en un formato que esta app no conoce. Cámbialo en tu ordenador.",
             fr: "Défini dans un format que cette app ne connaît pas. Modifiez-le sur votre ordinateur.",
             ja: "このアプリが対応していない形式で設定されています。コンピューターで変更してください。",
             ko: "이 앱이 모르는 형식으로 설정되어 있습니다. 컴퓨터에서 변경하세요.",
             ptBR: "Definido em um formato que este app não conhece. Altere no computador.",
             ru: "Задано в формате, который это приложение не знает. Измените на компьютере.",
             zh: "其设置格式不受此应用支持。请在电脑上更改。")
    }
    static func toolsLoadFailed(_ locale: Locale) -> String {
        text(locale, en: "Could not load the tools. Try again.",
             de: "Werkzeuge konnten nicht geladen werden. Versuche es erneut.",
             es: "No se pudieron cargar las herramientas. Inténtalo de nuevo.",
             fr: "Impossible de charger les outils. Réessayez.",
             ja: "ツールを読み込めませんでした。もう一度お試しください。",
             ko: "도구를 불러오지 못했습니다. 다시 시도하세요.",
             ptBR: "Não foi possível carregar as ferramentas. Tente novamente.",
             ru: "Не удалось загрузить инструменты. Повторите попытку.",
             zh: "无法加载工具。请重试。")
    }
    static func toolsSaveFailed(_ locale: Locale) -> String {
        text(locale, en: "Could not save the change. Try again.",
             de: "Die Änderung konnte nicht gespeichert werden. Versuche es erneut.",
             es: "No se pudo guardar el cambio. Inténtalo de nuevo.",
             fr: "Impossible d’enregistrer la modification. Réessayez.",
             ja: "変更を保存できませんでした。もう一度お試しください。",
             ko: "변경 사항을 저장하지 못했습니다. 다시 시도하세요.",
             ptBR: "Não foi possível salvar a alteração. Tente novamente.",
             ru: "Не удалось сохранить изменение. Повторите попытку.",
             zh: "无法保存更改。请重试。")
    }
    static func toolsChanged(_ locale: Locale) -> String {
        text(locale, en: "This list changed on another device. Save again to replace it.",
             de: "Diese Liste wurde auf einem anderen Gerät geändert. Sichere erneut, um sie zu ersetzen.",
             es: "Esta lista cambió en otro dispositivo. Guarda de nuevo para reemplazarla.",
             fr: "Cette liste a changé sur un autre appareil. Enregistrez à nouveau pour la remplacer.",
             ja: "このリストは別のデバイスで変更されました。置き換えるには、もう一度保存してください。",
             ko: "이 목록이 다른 기기에서 변경되었습니다. 바꾸려면 다시 저장하세요.",
             ptBR: "Esta lista mudou em outro dispositivo. Salve de novo para substituí-la.",
             ru: "Этот список изменён на другом устройстве. Сохраните ещё раз, чтобы заменить его.",
             zh: "此列表已在其他设备上更改。再次保存即可替换。")
    }
    static func toolsTooMany(_ max: Int, _ locale: Locale) -> String {
        text(locale, en: "Up to \(max) names in each list.",
             de: "Höchstens \(max) Namen pro Liste.",
             es: "Hasta \(max) nombres en cada lista.",
             fr: "Jusqu’à \(max) noms par liste.",
             ja: "各リストの名前は\(max)件までです。",
             ko: "목록마다 이름을 \(max)개까지 넣을 수 있습니다.",
             ptBR: "Até \(max) nomes em cada lista.",
             ru: "Не более \(max) имён в каждом списке.",
             zh: "每个列表最多 \(max) 个名称。")
    }
    static func toolsTooLong(_ max: Int, _ locale: Locale) -> String {
        text(locale, en: "Each name can be at most \(max) characters.",
             de: "Jeder Name darf höchstens \(max) Zeichen lang sein.",
             es: "Cada nombre puede tener como máximo \(max) caracteres.",
             fr: "Chaque nom peut comporter au plus \(max) caractères.",
             ja: "名前は\(max)文字以内にしてください。",
             ko: "이름은 \(max)자를 넘을 수 없습니다.",
             ptBR: "Cada nome pode ter no máximo \(max) caracteres.",
             ru: "Имя может содержать не более \(max) символов.",
             zh: "每个名称最多 \(max) 个字符。")
    }
    static func toolsAll(_ locale: Locale) -> String {
        text(locale, en: "Allow all",
             de: "Alle erlauben",
             es: "Permitir todo",
             fr: "Tout autoriser",
             ja: "すべて許可",
             ko: "모두 허용",
             ptBR: "Permitir tudo",
             ru: "Разрешить все",
             zh: "全部允许")
    }
    static func toolsOnly(_ locale: Locale) -> String {
        text(locale, en: "Only these",
             de: "Nur diese",
             es: "Solo estos",
             fr: "Seulement ceux-ci",
             ja: "これらのみ",
             ko: "이것만",
             ptBR: "Somente estes",
             ru: "Только эти",
             zh: "仅这些")
    }
    static func toolsAllBut(_ locale: Locale) -> String {
        text(locale, en: "All but these",
             de: "Alle außer diesen",
             es: "Todos menos estos",
             fr: "Tous sauf ceux-ci",
             ja: "これら以外すべて",
             ko: "이것만 빼고 모두",
             ptBR: "Todos menos estes",
             ru: "Все, кроме этих",
             zh: "除这些以外的全部")
    }
    static func toolsOnePerLine(_ locale: Locale) -> String {
        text(locale, en: "Enter one name per line.",
             de: "Gib einen Namen pro Zeile ein.",
             es: "Escribe un nombre por línea.",
             fr: "Saisissez un nom par ligne.",
             ja: "1行に1つずつ名前を入力してください。",
             ko: "한 줄에 이름을 하나씩 입력하세요.",
             ptBR: "Digite um nome por linha.",
             ru: "Вводите по одному имени в строке.",
             zh: "每行输入一个名称。")
    }
    static func toolsLimitNote(_ locale: Locale) -> String {
        text(locale, en: "A bot with tool limits runs only on providers that can keep to them. Others refuse its work.",
             de: "Ein Bot mit Werkzeuggrenzen läuft nur bei Anbietern, die sie einhalten können. Andere lehnen seine Arbeit ab.",
             es: "Un bot con límites de herramientas solo funciona con proveedores que puedan respetarlos. Los demás rechazan su trabajo.",
             fr: "Un bot aux outils limités ne fonctionne qu’avec les fournisseurs capables de respecter ces limites. Les autres refusent son travail.",
             ja: "ツールを制限したボットは、制限を守れるプロバイダーでのみ動作します。ほかのプロバイダーは作業を拒否します。",
             ko: "도구를 제한한 봇은 제한을 지킬 수 있는 제공자에서만 실행됩니다. 다른 제공자는 작업을 거부합니다.",
             ptBR: "Um bot com limites de ferramentas só funciona em provedores que conseguem respeitá-los. Os outros recusam o trabalho.",
             ru: "Бот с ограничениями работает только у провайдеров, которые могут их соблюдать. Остальные отклоняют его работу.",
             zh: "设有工具限制的机器人只能在能遵守限制的提供商上运行。其他提供商会拒绝其工作。")
    }
    static func toolsStopWarning(_ name: String, _ locale: Locale) -> String {
        text(locale, en: "Saving stops the running work of \(name).",
             de: "Beim Speichern wird die laufende Arbeit von \(name) gestoppt.",
             es: "Al guardar se detiene el trabajo en curso de \(name).",
             fr: "L’enregistrement arrête le travail en cours de \(name).",
             ja: "保存すると、\(name)の実行中の作業が停止します。",
             ko: "저장하면 \(name)의 진행 중인 작업이 중지됩니다.",
             ptBR: "Ao salvar, o trabalho em andamento de \(name) é interrompido.",
             ru: "При сохранении текущая работа \(name) будет остановлена.",
             zh: "保存后，\(name) 正在进行的工作会停止。")
    }
    static func toolsSave(_ locale: Locale) -> String {
        text(locale, en: "Save",
             de: "Speichern",
             es: "Guardar",
             fr: "Enregistrer",
             ja: "保存",
             ko: "저장",
             ptBR: "Salvar",
             ru: "Сохранить",
             zh: "保存")
    }
    static func cacheTitle(_ locale: Locale) -> String {
        text(locale, en: "Keep cache warm",
             de: "Cache warm halten",
             es: "Mantener la caché activa",
             fr: "Garder le cache actif",
             ja: "キャッシュを維持",
             ko: "캐시 유지",
             ptBR: "Manter o cache ativo",
             ru: "Поддерживать кэш",
             zh: "保持缓存")
    }
    static func cacheDetail(_ locale: Locale) -> String {
        text(locale, en: "After your own message in an open chat, the computer sends a small cached request about every 50 minutes for this long.",
             de: "Nach deiner eigenen Nachricht in einem offenen Chat sendet der Computer so lange etwa alle 50 Minuten eine kleine Anfrage aus dem Cache.",
             es: "Tras tu mensaje en un chat abierto, el ordenador envía una pequeña solicitud en caché cada 50 minutos aproximadamente durante este tiempo.",
             fr: "Après votre message dans une discussion ouverte, l’ordinateur envoie pendant cette durée une petite requête en cache toutes les 50 minutes environ.",
             ja: "開いているチャットで自分がメッセージを送ると、この時間のあいだ約50分ごとにキャッシュ済みの小さなリクエストを送ります。",
             ko: "열린 채팅에서 내가 메시지를 보낸 뒤 이 시간 동안 약 50분마다 캐시된 작은 요청을 보냅니다.",
             ptBR: "Depois da sua mensagem em um chat aberto, o computador envia uma pequena solicitação em cache a cada 50 minutos durante este período.",
             ru: "После вашего сообщения в открытом чате компьютер в течение этого времени примерно каждые 50 минут отправляет небольшой кэшированный запрос.",
             zh: "你在打开的聊天中发送消息后，电脑会在这段时间内约每 50 分钟发送一次小型缓存请求。")
    }
    static func toolKind(_ kind: SettingsBotToolKind, _ locale: Locale) -> String {
        kind == .skills ? skillsTitle(locale) : text(
            locale, en: "MCP servers", de: "MCP-Server", es: "Servidores MCP", fr: "Serveurs MCP", ja: "MCPサーバー", ko: "MCP 서버",
            ptBR: "Servidores MCP", ru: "Серверы MCP", zh: "MCP 服务器"
        )
    }
    /// Minutes in words, zero as off.
    static func cacheWindow(_ minutes: Int, _ locale: Locale) -> String {
        guard minutes > 0 else {
            return text(locale, en: "Off", de: "Aus", es: "No", fr: "Désactivé", ja: "オフ", ko: "끔", ptBR: "Desativado", ru: "Выкл.", zh: "关闭")
        }
        return Duration.seconds(minutes * 60).formatted(.units(allowed: [.hours, .minutes], width: .wide).locale(locale))
    }
}
