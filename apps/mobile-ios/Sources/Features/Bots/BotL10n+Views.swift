import Foundation

/// Copy shared by the bot views: labels, menu actions and spoken descriptions.
extension BotL10n {
    static func openBot(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "Open \(name)", de: "\(name) öffnen", es: "Abrir \(name)", fr: "Ouvrir \(name)", ja: "\(name)を開く",
            ko: "\(name) 열기", ptBR: "Abrir \(name)", ru: "Открыть \(name)", zh: "打开 \(name)"
        )
    }

    static func openBotNeedsYou(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "Open \(name), needs you", de: "\(name) öffnen, Eingriff nötig", es: "Abrir \(name), requiere tu atención",
            fr: "Ouvrir \(name), à traiter", ja: "\(name)を開く、対応が必要", ko: "\(name) 열기, 확인 필요",
            ptBR: "Abrir \(name), precisa de você", ru: "Открыть \(name), требуется ваше участие", zh: "打开 \(name)，待你处理"
        )
    }

    static func pinToTop(_ l: Locale) -> String {
        text(
            l, en: "Pin to top", de: "Oben anheften", es: "Fijar arriba", fr: "Épingler en haut", ja: "上部にピン留め",
            ko: "맨 위에 고정", ptBR: "Fixar no topo", ru: "Закрепить наверху", zh: "置顶"
        )
    }

    static func pinToTopDetail(_ l: Locale) -> String {
        text(
            l, en: "Shows this bot at the top of Bots on this phone.",
            de: "Zeigt diesen Bot auf diesem Telefon ganz oben unter Bots.",
            es: "Muestra este bot en la parte superior de Bots en este teléfono.",
            fr: "Affiche ce bot en haut de Bots sur ce téléphone.",
            ja: "このスマートフォンのボット一覧の上部に表示します。", ko: "이 휴대폰의 봇 화면 맨 위에 보여요.",
            ptBR: "Mostra este bot no topo de Bots neste telefone.",
            ru: "Показывает этого бота вверху списка ботов на этом телефоне.", zh: "在这部手机的机器人页面顶部显示此机器人。"
        )
    }

    static func pinsFull(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "\(count) bots are pinned, the most that fit. Unpin one first.",
            de: "\(count) Bots sind angeheftet, mehr passen nicht. Löse zuerst einen.",
            es: "Hay \(count) bots fijados, el máximo. Desfija uno primero.",
            fr: "\(count) bots sont épinglés, c’est le maximum. Désépinglez-en un d’abord.",
            ja: "\(count)件のボットをピン留め済みで、これが上限です。先に1件解除してください。",
            ko: "봇을 \(count)개까지 고정할 수 있어요. 먼저 하나를 고정 해제해 주세요.",
            ptBR: "\(count) bots estão fixados, o máximo possível. Desafixe um primeiro.",
            ru: "Закреплено ботов: \(count), это максимум. Сначала открепите одного.",
            zh: "已置顶 \(count) 个机器人，已达上限。请先取消置顶一个。"
        )
    }

    static func expanded(_ l: Locale) -> String {
        text(
            l, en: "Expanded", de: "Ausgeklappt", es: "Expandido", fr: "Développé", ja: "展開済み", ko: "펼쳐짐",
            ptBR: "Expandido", ru: "Развёрнуто", zh: "已展开"
        )
    }

    static func collapsed(_ l: Locale) -> String {
        text(
            l, en: "Collapsed", de: "Eingeklappt", es: "Contraído", fr: "Réduit", ja: "折りたたみ済み", ko: "접힘",
            ptBR: "Recolhido", ru: "Свёрнуто", zh: "已折叠"
        )
    }

    static func showLess(_ l: Locale) -> String {
        text(
            l, en: "Show less", de: "Weniger anzeigen", es: "Mostrar menos", fr: "Afficher moins", ja: "閉じる", ko: "접기",
            ptBR: "Mostrar menos", ru: "Свернуть", zh: "收起"
        )
    }

    static func showMore(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Show more (\(count))", de: "Mehr anzeigen (\(count))", es: "Mostrar más (\(count))",
            fr: "Afficher plus (\(count))", ja: "さらに表示 (\(count))", ko: "더 보기 (\(count))", ptBR: "Mostrar mais (\(count))",
            ru: "Показать ещё (\(count))", zh: "显示更多 (\(count))"
        )
    }

    static func noBotsYet(_ l: Locale) -> String {
        text(
            l, en: "No bots available yet.", de: "Noch keine Bots verfügbar.", es: "Aún no hay bots disponibles.",
            fr: "Aucun bot disponible pour le moment.", ja: "利用できるボットはまだありません。", ko: "아직 사용할 수 있는 봇이 없어요.",
            ptBR: "Ainda não há bots disponíveis.", ru: "Пока нет доступных ботов.", zh: "暂无可用的机器人。"
        )
    }

    static func ok(_ l: Locale) -> String {
        text(l, en: "OK", de: "OK", es: "OK", fr: "OK", ja: "OK", ko: "확인", ptBR: "OK", ru: "ОК", zh: "好")
    }

    static func copy(_ l: Locale) -> String {
        text(l, en: "Copy", de: "Kopieren", es: "Copiar", fr: "Copier", ja: "コピー", ko: "복사", ptBR: "Copiar", ru: "Копировать", zh: "复制")
    }

    static func retry(_ l: Locale) -> String {
        text(
            l, en: "Retry", de: "Erneut versuchen", es: "Reintentar", fr: "Réessayer", ja: "再試行", ko: "다시 시도",
            ptBR: "Tentar novamente", ru: "Повторить", zh: "重试"
        )
    }

    static func edit(_ l: Locale) -> String {
        text(l, en: "Edit", de: "Bearbeiten", es: "Editar", fr: "Modifier", ja: "編集", ko: "수정", ptBR: "Editar", ru: "Изменить", zh: "编辑")
    }

    static func discard(_ l: Locale) -> String {
        text(l, en: "Discard", de: "Verwerfen", es: "Descartar", fr: "Supprimer", ja: "破棄", ko: "삭제", ptBR: "Descartar", ru: "Удалить", zh: "丢弃")
    }

    static func dismiss(_ l: Locale) -> String {
        text(l, en: "Dismiss", de: "Ausblenden", es: "Descartar", fr: "Masquer", ja: "閉じる", ko: "닫기", ptBR: "Dispensar", ru: "Скрыть", zh: "忽略")
    }

    static func reason(_ text: String, _ l: Locale) -> String {
        self.text(
            l, en: "Reason: \(text)", de: "Grund: \(text)", es: "Motivo: \(text)", fr: "Raison : \(text)", ja: "理由：\(text)",
            ko: "이유: \(text)", ptBR: "Motivo: \(text)", ru: "Причина: \(text)", zh: "原因：\(text)"
        )
    }

    static func youSaid(_ text: String, at time: String, _ l: Locale) -> String {
        self.text(
            l, en: "You, \(time): \(text)", de: "Du, \(time): \(text)", es: "Tú, \(time): \(text)", fr: "Vous, \(time) : \(text)",
            ja: "あなた、\(time)：\(text)", ko: "나, \(time): \(text)", ptBR: "Você, \(time): \(text)", ru: "Вы, \(time): \(text)",
            zh: "你，\(time)：\(text)"
        )
    }

    static func failedReply(_ text: String, _ l: Locale) -> String {
        self.text(
            l, en: "Failed: \(text)", de: "Fehlgeschlagen: \(text)", es: "Error: \(text)", fr: "Échec : \(text)", ja: "失敗：\(text)",
            ko: "실패: \(text)", ptBR: "Falhou: \(text)", ru: "Ошибка: \(text)", zh: "失败：\(text)"
        )
    }

    static func newChat(_ l: Locale) -> String {
        text(
            l, en: "New chat", de: "Neuer Chat", es: "Nuevo chat", fr: "Nouvelle discussion", ja: "新しいチャット", ko: "새 대화",
            ptBR: "Novo chat", ru: "Новый чат", zh: "新聊天"
        )
    }

    static func chats(_ l: Locale) -> String {
        text(l, en: "Chats", de: "Chats", es: "Chats", fr: "Discussions", ja: "チャット", ko: "대화", ptBR: "Chats", ru: "Чаты", zh: "聊天")
    }

    static func closeChatHint(_ l: Locale) -> String {
        text(
            l, en: "Long press to close this chat", de: "Lange drücken, um diesen Chat zu schließen",
            es: "Mantén pulsado para cerrar este chat", fr: "Appui long pour fermer cette discussion",
            ja: "長押しでこのチャットを閉じます", ko: "길게 눌러 이 대화를 닫아요", ptBR: "Toque e segure para fechar este chat",
            ru: "Удерживайте, чтобы закрыть этот чат", zh: "长按可关闭此聊天"
        )
    }

    static func findInConversation(_ l: Locale) -> String {
        text(
            l, en: "Find in conversation", de: "In der Unterhaltung suchen", es: "Buscar en la conversación",
            fr: "Rechercher dans la conversation", ja: "会話内を検索", ko: "대화에서 찾기", ptBR: "Buscar na conversa",
            ru: "Поиск в разговоре", zh: "在对话中查找"
        )
    }

    static func home(_ l: Locale) -> String {
        text(
            l, en: "Home", de: "Start", es: "Inicio", fr: "Accueil", ja: "ホーム", ko: "홈", ptBR: "Início", ru: "Главная", zh: "首页"
        )
    }

    static func files(_ l: Locale) -> String {
        text(
            l, en: "Files", de: "Dateien", es: "Archivos", fr: "Fichiers", ja: "ファイル", ko: "파일", ptBR: "Arquivos", ru: "Файлы",
            zh: "文件"
        )
    }

    static func thinking(_ l: Locale) -> String {
        text(
            l, en: "Thinking", de: "Denkt nach", es: "Pensando", fr: "Réflexion en cours", ja: "思考中", ko: "생각 중", ptBR: "Pensando",
            ru: "Думает", zh: "正在思考"
        )
    }

    static func wrappingUp(_ l: Locale) -> String {
        text(
            l, en: "Wrapping up", de: "Schließt ab", es: "Terminando", fr: "Finalisation", ja: "仕上げ中", ko: "마무리 중",
            ptBR: "Finalizando", ru: "Завершает", zh: "正在收尾"
        )
    }

    static func botUnavailable(_ l: Locale) -> String {
        text(
            l, en: "This bot is no longer available on that computer.", de: "Dieser Bot ist auf dem Computer nicht mehr verfügbar.",
            es: "Este bot ya no está disponible en ese equipo.", fr: "Ce bot n’est plus disponible sur cette machine.",
            ja: "このボットは、そのマシンでは利用できなくなりました。", ko: "그 컴퓨터에서 이 봇을 더 이상 쓸 수 없어요.",
            ptBR: "Este bot não está mais disponível nesse computador.", ru: "Этот бот больше не доступен на том компьютере.",
            zh: "这个机器人在该设备上已不可用。"
        )
    }

    static func closeFind(_ l: Locale) -> String {
        text(
            l, en: "Close find", de: "Suche schließen", es: "Cerrar la búsqueda", fr: "Fermer la recherche", ja: "検索を閉じる",
            ko: "찾기 닫기", ptBR: "Fechar a busca", ru: "Закрыть поиск", zh: "关闭查找"
        )
    }

    static func opensHome(_ name: String, _ l: Locale) -> String {
        text(
            l, en: "Opens \(name)'s home and routines", de: "Öffnet Startseite und Routinen von \(name)",
            es: "Abre el inicio y las rutinas de \(name)", fr: "Ouvre l’accueil et les routines de \(name)",
            ja: "\(name)のホームとルーティンを開きます", ko: "\(name)의 홈과 루틴을 열어요",
            ptBR: "Abre o início e as rotinas de \(name)", ru: "Открывает главную и сценарии: \(name)",
            zh: "打开 \(name) 的主页和例行任务"
        )
    }

    static func botUpdate(_ name: String, at time: String, _ l: Locale) -> String {
        text(
            l, en: "\(name) · Update · \(time)", de: "\(name) · Update · \(time)", es: "\(name) · Actualización · \(time)",
            fr: "\(name) · Mise à jour · \(time)", ja: "\(name) · 更新 · \(time)", ko: "\(name) · 업데이트 · \(time)",
            ptBR: "\(name) · Atualização · \(time)", ru: "\(name) · Обновление · \(time)", zh: "\(name) · 更新 · \(time)"
        )
    }

    // MARK: - Bot status line

    static func working(_ l: Locale) -> String {
        text(
            l, en: "Working", de: "Arbeitet", es: "Trabajando", fr: "En cours", ja: "作業中", ko: "작업 중", ptBR: "Trabalhando",
            ru: "Работает", zh: "工作中"
        )
    }

    /// Whole minutes of a running turn, shown as minutes below an hour and as hours (and minutes) above.
    static func workingFor(minutes total: Int, _ l: Locale) -> String {
        let hours = total / 60
        let minutes = total % 60
        func span(_ hourUnit: String, _ minuteUnit: String, gap: String = " ", join: String = " ") -> String {
            if hours == 0 { return "\(minutes)\(gap)\(minuteUnit)" }
            if minutes == 0 { return "\(hours)\(gap)\(hourUnit)" }
            return "\(hours)\(gap)\(hourUnit)\(join)\(minutes)\(gap)\(minuteUnit)"
        }
        return text(
            l, en: "Working \(span("h", "m", gap: ""))", de: "Arbeitet seit \(span("Std.", "Min."))",
            es: "Trabajando: \(span("h", "min"))", fr: "En cours : \(span("h", "min"))",
            ja: "作業中 \(span("時間", "分", gap: "", join: ""))", ko: "\(span("시간", "분", gap: ""))째 작업 중",
            ptBR: "Trabalhando há \(span("h", "min"))", ru: "Работает: \(span("ч", "мин"))",
            zh: "已工作 \(span("小时", "分钟"))"
        )
    }

    static func itemsNeedYou(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: count == 1 ? "1 item needs you" : "\(count) items need you", de: "Wartet auf dich: \(count)",
            es: "Pendientes para ti: \(count)", fr: "À traiter : \(count)", ja: "対応が必要な項目：\(count)",
            ko: "확인할 항목 \(count)개", ptBR: "Pendentes para você: \(count)", ru: "Ожидают вас: \(count)",
            zh: "待你处理：\(count)"
        )
    }

    static func pairedMachine(_ l: Locale) -> String {
        text(
            l, en: "Paired machine", de: "Gekoppelter Computer", es: "Equipo emparejado", fr: "Machine appairée",
            ja: "ペアリング済みのマシン", ko: "페어링된 컴퓨터", ptBR: "Máquina pareada", ru: "Сопряжённый компьютер",
            zh: "已配对的设备"
        )
    }

    static func mainAssistant(_ l: Locale) -> String {
        text(
            l, en: "Main assistant", de: "Hauptassistent", es: "Asistente principal", fr: "Assistant principal",
            ja: "メインアシスタント", ko: "기본 도우미", ptBR: "Assistente principal", ru: "Главный ассистент", zh: "主助手"
        )
    }

    static func memberBot(_ l: Locale) -> String {
        text(
            l, en: "Member bot", de: "Mitglieds-Bot", es: "Bot miembro", fr: "Bot membre", ja: "メンバーボット", ko: "멤버 봇",
            ptBR: "Bot membro", ru: "Бот-участник", zh: "成员机器人"
        )
    }
}
