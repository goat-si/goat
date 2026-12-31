import Foundation

/// Chat screen copy in all nine languages of the app. Properties follow the active app locale.
public enum GoatBotChatCopy {
    /// RN unresolved roster with a retry (GoatBotRouteScreen.tsx:270-285).
    public static var rosterSyncing: String { localizedRosterSyncing() }
    public static var tryAgain: String { localizedTryAgain() }

    public static func localizedRosterSyncing(locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale,
                     en: "Syncing your bots and recent activity.",
                     de: "Bots und letzte Aktivitäten werden synchronisiert.",
                     es: "Sincronizando tus bots y la actividad reciente.",
                     fr: "Synchronisation de vos bots et de l’activité récente.",
                     ja: "ボットと最近のアクティビティを同期しています。",
                     ko: "봇과 최근 활동을 동기화하는 중입니다.",
                     ptBR: "Sincronizando seus bots e a atividade recente.",
                     ru: "Синхронизация ботов и недавней активности.",
                     zh: "正在同步你的机器人和最近活动。")
    }

    public static func localizedTryAgain(locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Try again", de: "Erneut versuchen", es: "Intentar de nuevo", fr: "Réessayer",
                     ja: "再試行", ko: "다시 시도", ptBR: "Tentar novamente", ru: "Попробовать снова", zh: "重试")
    }

    /// RN named member missing from the roster (GoatBotRouteScreen.tsx:272).
    public static var botUnavailable: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "This bot isn't available.",
                     de: "Dieser Bot ist nicht verfügbar.",
                     es: "Este bot no está disponible.",
                     fr: "Ce bot n’est pas disponible.",
                     ja: "このボットは利用できません。",
                     ko: "이 봇은 사용할 수 없습니다.",
                     ptBR: "Este bot não está disponível.",
                     ru: "Этот бот недоступен.",
                     zh: "此机器人不可用。")
    }

    /// RN close confirmation (MobileBotChatSwitcher.tsx:177-181).
    public static var closeTitle: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Close this chat?", de: "Diesen Chat schließen?", es: "¿Cerrar este chat?",
                     fr: "Fermer ce chat ?", ja: "このチャットを閉じますか？", ko: "이 대화를 닫을까요?",
                     ptBR: "Fechar este chat?", ru: "Закрыть этот чат?", zh: "要关闭此聊天吗？")
    }
    public static var closeMessage: String {
        BotL10n.text(GoatL10n.activeLocale, en: "You can reopen it later.", de: "Du kannst ihn später wieder öffnen.",
                     es: "Puedes volver a abrirlo más tarde.", fr: "Vous pourrez le rouvrir plus tard.",
                     ja: "後でもう一度開けます。", ko: "나중에 다시 열 수 있습니다.", ptBR: "Você pode reabri-lo depois.",
                     ru: "Его можно будет открыть снова.", zh: "稍后可以重新打开。")
    }
    public static var closeConfirm: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Close chat", de: "Chat schließen", es: "Cerrar chat",
                     fr: "Fermer le chat", ja: "チャットを閉じる", ko: "대화 닫기", ptBR: "Fechar chat",
                     ru: "Закрыть чат", zh: "关闭聊天")
    }
    public static var cancel: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Cancel", de: "Abbrechen", es: "Cancelar", fr: "Annuler",
                     ja: "キャンセル", ko: "취소", ptBR: "Cancelar", ru: "Отмена", zh: "取消")
    }
    public static func newChat(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "New chat", de: "Neuer Chat", es: "Nuevo chat", fr: "Nouveau chat",
                     ja: "新しいチャット", ko: "새 대화", ptBR: "Novo chat", ru: "Новый чат", zh: "新建聊天")
    }
    public static func reopenChat(_ title: String, _ locale: Locale) -> String {
        BotL10n.text(locale, en: "Reopen “\(title)”", de: "„\(title)“ wieder öffnen", es: "Volver a abrir «\(title)»",
                     fr: "Rouvrir « \(title) »", ja: "「\(title)」をもう一度開く", ko: "“\(title)” 다시 열기",
                     ptBR: "Reabrir “\(title)”", ru: "Открыть снова «\(title)»", zh: "重新打开“\(title)”")
    }
    public static func closedChats(_ locale: Locale) -> String {
        BotL10n.text(locale, en: "Closed chats", de: "Geschlossene Chats", es: "Chats cerrados", fr: "Chats fermés",
                     ja: "閉じたチャット", ko: "닫은 대화", ptBR: "Chats fechados", ru: "Закрытые чаты", zh: "已关闭的聊天")
    }
    public static var sendsWhenBackOnline: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Sends when back online", de: "Wird gesendet, sobald wieder online",
                     es: "Se enviará al recuperar la conexión", fr: "Envoi au retour de la connexion",
                     ja: "オンラインに戻ると送信されます", ko: "다시 연결되면 보내요", ptBR: "Envia quando voltar a ficar online",
                     ru: "Отправится после восстановления связи", zh: "恢复在线后发送")
    }
    public static var notDelivered: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Not Delivered", de: "Nicht zugestellt", es: "No entregado",
                     fr: "Non distribué", ja: "未配信", ko: "전송되지 않음", ptBR: "Não entregue",
                     ru: "Не доставлено", zh: "未送达")
    }

    public static var addToMessage: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Add to message", de: "Zur Nachricht hinzufügen",
                     es: "Añadir al mensaje", fr: "Ajouter au message", ja: "メッセージに追加", ko: "메시지에 추가",
                     ptBR: "Adicionar à mensagem", ru: "Добавить в сообщение", zh: "添加到消息")
    }
    public static var addDisabledHint: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "Opens once this chat can send messages again.",
                     de: "Wird verfügbar, sobald dieser Chat wieder Nachrichten senden kann.",
                     es: "Se abrirá cuando este chat pueda volver a enviar mensajes.",
                     fr: "S’ouvrira quand ce chat pourra de nouveau envoyer des messages.",
                     ja: "このチャットで再びメッセージを送信できるようになると開けます。",
                     ko: "이 채팅에서 다시 메시지를 보낼 수 있게 되면 열립니다.",
                     ptBR: "Abre quando este chat puder enviar mensagens novamente.",
                     ru: "Откроется, когда из этого чата снова можно будет отправлять сообщения.",
                     zh: "此聊天恢复发送消息后即可打开。")
    }
    static var preparingAttachment: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "Preparing attachment…",
                     de: "Anhang wird vorbereitet…",
                     es: "Preparando archivo adjunto…",
                     fr: "Préparation de la pièce jointe…",
                     ja: "添付ファイルを準備中…",
                     ko: "첨부 파일 준비 중…",
                     ptBR: "Preparando anexo…",
                     ru: "Подготовка вложения…",
                     zh: "正在准备附件…")
    }
    static var attachmentRelayUnavailable: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "The bot’s computer isn’t ready to receive files. Try again or connect to it directly.",
                     de: "Der Computer des Bots kann gerade keine Dateien empfangen. Versuche es erneut oder verbinde dich direkt mit ihm.",
                     es: "El equipo del bot aún no puede recibir archivos. Inténtalo de nuevo o conéctate directamente a ese equipo.",
                     fr: "L’ordinateur du bot ne peut pas recevoir de fichiers pour le moment. Réessayez ou connectez-vous directement à cet ordinateur.",
                     ja: "ボットのコンピュータは現在ファイルを受け取れません。もう一度試すか、そのコンピュータに直接接続してください。",
                     ko: "봇이 있는 컴퓨터에서 지금 파일을 받을 수 없어요. 다시 시도하거나 그 컴퓨터에 직접 연결해 주세요.",
                     ptBR: "O computador do bot ainda não pode receber arquivos. Tente novamente ou conecte-se diretamente a ele.",
                     ru: "Компьютер бота пока не может принимать файлы. Повторите попытку или подключитесь к нему напрямую.",
                     zh: "机器人所在的电脑暂时无法接收文件。请重试或直接连接该电脑。")
    }
    public static var photoLibrary: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Photo Library", de: "Fotomediathek", es: "Fototeca", fr: "Photothèque",
                     ja: "写真ライブラリ", ko: "사진 보관함", ptBR: "Fototeca", ru: "Медиатека", zh: "照片图库")
    }
    public static var takePhoto: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Take Photo", de: "Foto aufnehmen", es: "Hacer foto",
                     fr: "Prendre une photo", ja: "写真を撮る", ko: "사진 찍기", ptBR: "Tirar foto",
                     ru: "Сделать фото", zh: "拍照")
    }
    public static var chooseFiles: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Choose Files", de: "Dateien auswählen", es: "Elegir archivos",
                     fr: "Choisir des fichiers", ja: "ファイルを選択", ko: "파일 선택", ptBR: "Escolher arquivos",
                     ru: "Выбрать файлы", zh: "选择文件")
    }
    public static var resetSession: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Reset session", de: "Sitzung zurücksetzen", es: "Restablecer sesión",
                     fr: "Réinitialiser la session", ja: "セッションをリセット", ko: "세션 재설정",
                     ptBR: "Redefinir sessão", ru: "Сбросить сеанс", zh: "重置会话")
    }
    public static var resetBotMemory: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Reset bot memory", de: "Bot-Speicher zurücksetzen",
                     es: "Restablecer memoria del bot", fr: "Réinitialiser la mémoire du bot",
                     ja: "ボットのメモリをリセット", ko: "봇 메모리 재설정", ptBR: "Redefinir memória do bot",
                     ru: "Сбросить память бота", zh: "重置机器人记忆")
    }
    public static var takePhotoFailed: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Could not take photo", de: "Foto konnte nicht aufgenommen werden",
                     es: "No se pudo hacer la foto", fr: "Impossible de prendre la photo", ja: "写真を撮影できませんでした",
                     ko: "사진을 찍지 못했습니다", ptBR: "Não foi possível tirar a foto", ru: "Не удалось сделать фото",
                     zh: "无法拍照")
    }
    /// RN showComposerCameraRefusal, no camera (threads/composerCameraRefusal.ts:31-34).
    public static var cameraUnavailableTitle: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Camera unavailable", de: "Kamera nicht verfügbar",
                     es: "Cámara no disponible", fr: "Appareil photo indisponible", ja: "カメラを使用できません",
                     ko: "카메라를 사용할 수 없음", ptBR: "Câmera indisponível", ru: "Камера недоступна", zh: "相机不可用")
    }
    public static var cameraUnavailableMessage: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "This device has no camera to take a photo with. Choose one from your Photo Library instead.",
                     de: "Dieses Gerät hat keine Kamera für Fotos. Wähle stattdessen ein Foto aus der Fotomediathek.",
                     es: "Este dispositivo no tiene cámara para hacer fotos. Elige una de tu fototeca.",
                     fr: "Cet appareil n’a pas d’appareil photo. Choisissez plutôt une image dans votre photothèque.",
                     ja: "このデバイスには写真を撮るカメラがありません。代わりに写真ライブラリから選んでください。",
                     ko: "이 기기에는 사진을 찍을 카메라가 없습니다. 대신 사진 보관함에서 선택하세요.",
                     ptBR: "Este dispositivo não tem câmera para tirar fotos. Escolha uma da sua Fototeca.",
                     ru: "На этом устройстве нет камеры. Выберите фото из медиатеки.",
                     zh: "此设备没有可用于拍照的相机。请改从照片图库中选择。")
    }
    public static var attachFailed: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Could not attach file", de: "Datei konnte nicht angehängt werden",
                     es: "No se pudo adjuntar el archivo", fr: "Impossible de joindre le fichier",
                     ja: "ファイルを添付できませんでした", ko: "파일을 첨부하지 못했습니다",
                     ptBR: "Não foi possível anexar o arquivo", ru: "Не удалось прикрепить файл", zh: "无法添加附件")
    }
    public static var resetSessionFailed: String {
        BotL10n.text(GoatL10n.activeLocale, en: "Could not reset the bot session",
                     de: "Bot-Sitzung konnte nicht zurückgesetzt werden", es: "No se pudo restablecer la sesión del bot",
                     fr: "Impossible de réinitialiser la session du bot", ja: "ボットのセッションをリセットできませんでした",
                     ko: "봇 세션을 재설정하지 못했습니다", ptBR: "Não foi possível redefinir a sessão do bot",
                     ru: "Не удалось сбросить сеанс бота", zh: "无法重置机器人会话")
    }
    public static var resetMemoryDone: String {
        BotL10n.text(GoatL10n.activeLocale,
                     en: "Bot memory reset. Active sessions will start fresh without prior memory.",
                     de: "Bot-Speicher zurückgesetzt. Aktive Sitzungen starten neu ohne frühere Erinnerungen.",
                     es: "Memoria del bot restablecida. Las sesiones activas empezarán de cero sin la memoria anterior.",
                     fr: "Mémoire du bot réinitialisée. Les sessions actives repartiront de zéro, sans la mémoire précédente.",
                     ja: "ボットのメモリをリセットしました。実行中のセッションは以前のメモリなしで新しく始まります。",
                     ko: "봇 메모리를 재설정했습니다. 활성 세션은 이전 메모리 없이 새로 시작합니다.",
                     ptBR: "Memória do bot redefinida. As sessões ativas começarão do zero, sem a memória anterior.",
                     ru: "Память бота сброшена. Активные сеансы начнутся заново без прежней памяти.",
                     zh: "机器人记忆已重置。活动会话将在没有旧记忆的情况下重新开始。")
    }
    public static var keptOnMemoryReset: String { keptOnMemoryReset(locale: GoatL10n.activeLocale) }

    private static func keptOnMemoryReset(locale: Locale) -> String {
        BotL10n.text(locale,
                     en: "Keeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript.",
                     de: "Bot-Konfiguration, Anweisungen, Routinen, geteilter globaler Speicher, Speicher anderer Bots und der Chatverlauf bleiben erhalten.",
                     es: "Se conservan la configuración del bot, las instrucciones, las rutinas, la memoria global compartida, la memoria de otros bots y el historial del chat.",
                     fr: "La configuration du bot, les instructions, les routines, la mémoire globale partagée, la mémoire des autres bots et l’historique du chat sont conservés.",
                     ja: "ボットの設定、指示、ルーティン、共有グローバルメモリ、他のボットのメモリ、チャット履歴は保持されます。",
                     ko: "봇 설정, 지침, 루틴, 공유 전역 메모리, 다른 봇의 메모리, 채팅 기록은 유지됩니다.",
                     ptBR: "A configuração do bot, as instruções, as rotinas, a memória global compartilhada, a memória de outros bots e o histórico do chat são mantidos.",
                     ru: "Настройки бота, инструкции, расписания, общая глобальная память, память других ботов и история чата сохраняются.",
                     zh: "机器人配置、指令、例行任务、共享全局记忆、其他机器人的记忆以及聊天记录都会保留。")
    }

    /// RN confirmResetMobileBotMemory (GoatBotScreen.tsx:1348-1366).
    public static func resetMemoryTitle(_ name: String, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Reset \(name)'s memory?", de: "Speicher von \(name) zurücksetzen?",
                     es: "¿Restablecer la memoria de \(name)?", fr: "Réinitialiser la mémoire de \(name) ?",
                     ja: "\(name) のメモリをリセットしますか？", ko: "\(name)의 메모리를 재설정할까요?",
                     ptBR: "Redefinir a memória de \(name)?", ru: "Сбросить память \(name)?", zh: "要重置 \(name) 的记忆吗？")
    }
    public static func resetMemoryMessage(_ name: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let wiped = BotL10n.text(
            locale,
            en: "Wipes \(name)'s MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.",
            de: "Löscht MEMORY.md von \(name), bot-bezogene episodische und semantische Speichereinträge, Suchindexeinträge und live eingefügten Speicher.",
            es: "Borra el MEMORY.md de \(name), los registros de memoria episódica y semántica del bot, las entradas del índice de búsqueda y la memoria inyectada en vivo.",
            fr: "Efface le MEMORY.md de \(name), les souvenirs épisodiques et sémantiques propres au bot, les entrées de l’index de recherche et la mémoire injectée en direct.",
            ja: "\(name) の MEMORY.md、ボット固有のエピソード記憶と意味記憶の記録、検索インデックスの項目、実行中に注入されたメモリを消去します。",
            ko: "\(name)의 MEMORY.md, 봇 전용 일화 기억과 의미 기억 기록, 검색 색인 항목, 실행 중에 주입된 메모리를 삭제합니다.",
            ptBR: "Apaga o MEMORY.md de \(name), os registros de memória episódica e semântica do bot, as entradas do índice de busca e a memória injetada em tempo real.",
            ru: "Стирает MEMORY.md бота \(name), записи его эпизодической и семантической памяти, элементы поискового индекса и память, добавленную в работающие сеансы.",
            zh: "将清除 \(name) 的 MEMORY.md、该机器人专属的情景记忆和语义记忆记录、搜索索引条目以及实时注入的记忆。"
        )
        return "\(wiped)\n\n\(keptOnMemoryReset(locale: locale))"
    }
    public static func removeAttachment(_ name: String, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Remove \(name)", de: "\(name) entfernen", es: "Quitar \(name)", fr: "Retirer \(name)",
                     ja: "\(name) を削除", ko: "\(name) 제거", ptBR: "Remover \(name)", ru: "Убрать \(name)",
                     zh: "移除 \(name)")
    }
    public static func placeholder(_ title: String, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Message \(title)", de: "Nachricht an \(title)", es: "Mensaje para \(title)",
                     fr: "Message à \(title)", ja: "\(title) にメッセージ", ko: "\(title)에게 메시지 보내기",
                     ptBR: "Mensagem para \(title)", ru: "Сообщение для \(title)", zh: "给 \(title) 发消息")
    }
    public static func stop(_ title: String, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Stop \(title)'s current turn", de: "Aktuellen Durchgang von \(title) stoppen",
                     es: "Detener el turno actual de \(title)", fr: "Arrêter le tour en cours de \(title)",
                     ja: "\(title) の実行中の処理を停止", ko: "\(title)의 현재 작업 중지",
                     ptBR: "Parar o turno atual de \(title)", ru: "Остановить текущий ход \(title)",
                     zh: "停止 \(title) 的当前回合")
    }
    public static func stopping(_ title: String, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Stopping \(title)'s current turn", de: "Aktueller Durchgang von \(title) wird gestoppt",
                     es: "Deteniendo el turno actual de \(title)", fr: "Arrêt du tour en cours de \(title)",
                     ja: "\(title) の実行中の処理を停止しています", ko: "\(title)의 현재 작업 중지 중",
                     ptBR: "Parando o turno atual de \(title)", ru: "Останавливается текущий ход \(title)",
                     zh: "正在停止 \(title) 的当前回合")
    }
}
