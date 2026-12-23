import Foundation

extension GoatBotHomeL10n {
    // MARK: - Routines & Check-In

    public static func newRoutine(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "New routine", de: "Neue Routine", es: "Nueva rutina", fr: "Nouvelle routine", ja: "新しいルーティン",
            ko: "새 루틴", ptBR: "Nova rotina", ru: "Новая рутина", zh: "新建例行任务")
    }

    public static func noRoutinesTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "No routines yet", de: "Noch keine Routinen", es: "Aún no hay rutinas",
            fr: "Aucune routine pour l’instant", ja: "ルーティンはまだありません", ko: "등록된 루틴이 없습니다",
            ptBR: "Ainda não há rotinas", ru: "Рутин пока нет", zh: "还没有例行任务")
    }

    public static func loadingRoutines(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Loading routines…", de: "Routinen werden geladen…", es: "Cargando rutinas…",
            fr: "Chargement des routines…", ja: "ルーティンを読み込み中…", ko: "루틴 불러오는 중…", ptBR: "Carregando rotinas…",
            ru: "Загрузка рутин…", zh: "正在加载例行任务…")
    }

    public static func routinesLoadFailed(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Couldn't load routines. Try again",
            de: "Routinen konnten nicht geladen werden. Erneut versuchen",
            es: "No se pudieron cargar las rutinas. Reintentar", fr: "Impossible de charger les routines. Réessayer",
            ja: "ルーティンを読み込めませんでした。再試行", ko: "루틴을 불러오지 못했습니다. 다시 시도",
            ptBR: "Não foi possível carregar as rotinas. Tentar novamente",
            ru: "Не удалось загрузить рутины. Повторить", zh: "无法加载例行任务。重试")
    }

    public static func showMore(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Show more", de: "Mehr anzeigen", es: "Mostrar más", fr: "Afficher plus", ja: "さらに表示",
            ko: "더 보기", ptBR: "Mostrar mais", ru: "Показать больше", zh: "展开")
    }

    public static func showMore(count: Int, locale: Locale) -> String { "\(showMore(locale: locale)) (\(count))" }

    public static func showLess(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Show less", de: "Weniger anzeigen", es: "Mostrar menos", fr: "Afficher moins", ja: "表示を減らす",
            ko: "접기", ptBR: "Mostrar menos", ru: "Показать меньше", zh: "收起")
    }

    public static func showWork(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Show work", de: "Aufgaben anzeigen", es: "Mostrar trabajo", fr: "Afficher le travail",
            ja: "作業を表示", ko: "작업 보기", ptBR: "Mostrar trabalho", ru: "Показать задачи", zh: "显示工作")
    }

    public static func hideWork(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Hide work", de: "Aufgaben ausblenden", es: "Ocultar trabajo", fr: "Masquer le travail",
            ja: "作業を非表示", ko: "작업 숨기기", ptBR: "Ocultar trabalho", ru: "Скрыть задачи", zh: "隐藏工作")
    }

    public static func snoozedTitle(count: Int, locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Snoozed (\(count))", de: "Zurückgestellt (\(count))", es: "Pospuesto (\(count))",
            fr: "En veille (\(count))", ja: "スヌーズ中 (\(count))", ko: "다시 알림 (\(count))", ptBR: "Adiado (\(count))",
            ru: "Отложено (\(count))", zh: "已稍后提醒 (\(count))")
    }

    public static func activityTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Activity", de: "Aktivität", es: "Actividad", fr: "Activité", ja: "アクティビティ", ko: "활동",
            ptBR: "Atividade", ru: "Активность", zh: "动态")
    }

    public static func noOtherWork(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "No other work.", de: "Keine weiteren Aufgaben.", es: "No hay más trabajo.",
            fr: "Aucun autre travail.", ja: "他の作業はありません。", ko: "추가 작업이 없습니다.", ptBR: "Nenhum outro trabalho.",
            ru: "Других задач нет.", zh: "没有其他工作。")
    }

    public static func hiddenBotsTitle(count: Int, locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Hidden bots (\(count))", de: "Ausgeblendete Bots (\(count))", es: "Bots ocultos (\(count))",
            fr: "Bots masqués (\(count))", ja: "非表示のボット (\(count))", ko: "숨긴 봇 (\(count))",
            ptBR: "Bots ocultos (\(count))", ru: "Скрытые боты (\(count))", zh: "已隐藏的机器人 (\(count))")
    }

    public static func hideBotAction(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Hide bot", de: "Bot ausblenden", es: "Ocultar bot", fr: "Masquer le bot", ja: "ボットを非表示",
            ko: "봇 숨기기", ptBR: "Ocultar bot", ru: "Скрыть бота", zh: "隐藏机器人")
    }

    public static func unhideBotAction(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Show bot", de: "Bot einblenden", es: "Mostrar bot", fr: "Afficher le bot", ja: "ボットを表示",
            ko: "봇 표시", ptBR: "Mostrar bot", ru: "Показать бота", zh: "显示机器人")
    }

    public static func hiddenBadge(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "hidden", de: "ausgeblendet", es: "oculto", fr: "masqué", ja: "非表示", ko: "숨김", ptBR: "oculto",
            ru: "скрыт", zh: "已隐藏")
    }

    public static func runNow(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Run now", de: "Jetzt ausführen", es: "Ejecutar ahora", fr: "Exécuter maintenant",
            ja: "今すぐ実行", ko: "지금 실행", ptBR: "Executar agora", ru: "Запустить сейчас", zh: "立即运行")
    }

    public static func edit(locale: Locale) -> String { GoatL10n.string(.actionEdit, locale: locale) }
    public static func delete(locale: Locale) -> String { GoatL10n.string(.actionDelete, locale: locale) }
    public static func cancel(locale: Locale) -> String { GoatL10n.string(.actionCancel, locale: locale) }
    public static func save(locale: Locale) -> String { GoatL10n.string(.actionSave, locale: locale) }

    public static func recentRunsLabel(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Recent runs", de: "Letzte Ausführungen", es: "Ejecuciones recientes",
            fr: "Exécutions récentes", ja: "最近の実行", ko: "최근 실행", ptBR: "Execuções recentes", ru: "Недавние запуски",
            zh: "最近运行")
    }

    public static func couldNotReadRuns(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Couldn't read runs", de: "Ausführungen konnten nicht gelesen werden",
            es: "No se pudieron leer las ejecuciones", fr: "Impossible de lire les exécutions", ja: "実行履歴を読み込めませんでした",
            ko: "최근 실행 기록을 불러오지 못했습니다", ptBR: "Não foi possível ler as execuções", ru: "Не удалось прочитать запуски",
            zh: "无法读取运行记录")
    }

    public static func checkInTitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Check in on me", de: "Regelmäßiger Check-in", es: "Revisión periódica", fr: "Point régulier",
            ja: "定期チェックイン", ko: "정기 체크인", ptBR: "Check-in periódico", ru: "Регулярная проверка", zh: "定期查看")
    }

    public static func checkInSubtitle(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Checks your open work and messages you only when needed",
            de: "Prüft deine offenen Aufgaben und meldet sich nur bei Bedarf",
            es: "Revisa tu trabajo pendiente y te escribe solo cuando hace falta",
            fr: "Vérifie votre travail en cours et ne vous écrit qu’en cas de besoin",
            ja: "未完了の作業を確認し、必要なときだけメッセージを送ります", ko: "열린 작업을 살펴보고 확인이 필요할 때만 알려드려요",
            ptBR: "Verifica seu trabalho em aberto e só envia mensagem quando necessário",
            ru: "Проверяет открытые задачи и пишет только при необходимости", zh: "查看未完成的工作，仅在需要时给你发消息")
    }

    public static func checkInTimeLabel(locale: Locale) -> String {
        BotL10n.text(
            locale, en: "Time", de: "Uhrzeit", es: "Hora", fr: "Heure", ja: "時刻", ko: "시간", ptBR: "Horário",
            ru: "Время", zh: "时间")
    }

    public static func checkInHelp(botName: String, existing: Bool, locale: Locale) -> String {
        let english = GoatBotRoutineCrudCopy.checkInHelp(botName: botName, existing: existing)
        if existing {
            return BotL10n.text(
                locale, en: english,
                de: "\(botName) meldet sich bereits regelmäßig. Speichere, um die Zeit zu ändern.",
                es: "\(botName) ya hace revisiones periódicas. Guarda para cambiar la hora.",
                fr: "\(botName) fait déjà un point régulier. Enregistrez pour changer l’horaire.",
                ja: "\(botName)はすでに定期チェックインを実行しています。保存すると時刻が変更されます。",
                ko: "\(botName)이(가) 이미 정기 체크인을 실행 중입니다. 저장하면 시간이 변경됩니다.",
                ptBR: "\(botName) já faz check-ins periódicos. Salve para mudar o horário.",
                ru: "\(botName) уже регулярно проверяет ваши задачи. Сохраните, чтобы изменить время.",
                zh: "\(botName)已在定期查看。保存即可更改时间。")
        }
        return BotL10n.text(
            locale, en: english,
            de: "\(botName) sieht deine offenen Aufgaben durch und meldet sich nur, wenn du gebraucht wirst.",
            es: "\(botName) revisa tu trabajo pendiente y te escribe solo cuando algo requiere tu atención.",
            fr: "\(botName) passe en revue votre travail en cours et ne vous écrit que lorsque votre attention est requise.",
            ja: "\(botName)が未完了の作業を確認し、対応が必要なときだけメッセージを送ります。", ko: "\(botName)이(가) 열린 작업을 살펴보고 확인이 필요할 때만 짧게 알려드려요.",
            ptBR: "\(botName) analisa seu trabalho em aberto e só envia mensagem quando algo precisa de você.",
            ru: "\(botName) просматривает открытые задачи и пишет, только когда требуется ваше участие.",
            zh: "\(botName)会查看你未完成的工作，仅在需要你处理时发消息。")
    }

    /// `day` counts from Sunday = 0, like `GoatBotCheckIn.weekdayLabels`.
    public static func weekdayLabel(_ day: Int, locale: Locale) -> String {
        let english = GoatBotCheckIn.weekdayLabels
        guard english.indices.contains(day) else { return "" }
        return BotL10n.text(
            locale, en: english[day],
            de: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"][day],
            es: ["dom", "lun", "mar", "mié", "jue", "vie", "sáb"][day],
            fr: ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."][day],
            ja: ["日", "月", "火", "水", "木", "金", "土"][day],
            ko: ["일", "월", "화", "수", "목", "금", "토"][day],
            ptBR: ["dom.", "seg.", "ter.", "qua.", "qui.", "sex.", "sáb."][day],
            ru: ["вс", "пн", "вт", "ср", "чт", "пт", "сб"][day],
            zh: ["周日", "周一", "周二", "周三", "周四", "周五", "周六"][day])
    }

    public static func routinesEmptyNext(botName: String, canDraft: Bool, locale: Locale) -> String {
        let english = GoatBotRoutineCopy.emptyNext(botName: botName, canDraft: canDraft)
        if canDraft {
            return BotL10n.text(
                locale, en: english,
                de: "Bitte \(botName) im Chat, eine Routine einzurichten, oder starte mit „Neue Routine“.",
                es: "Pide a \(botName) en el chat que configure una rutina o empieza con «Nueva rutina».",
                fr: "Demandez à \(botName) dans le chat de configurer une routine, ou commencez avec « Nouvelle routine ».",
                ja: "チャットで\(botName)にルーティンの設定を依頼するか、「新しいルーティン」から始めてください。",
                ko: "채팅에서 \(botName)에게 루틴 설정을 요청하거나 새 루틴을 눌러 시작하세요.",
                ptBR: "Peça a \(botName) no chat para configurar uma rotina ou comece por “Nova rotina”.",
                ru: "Попросите \(botName) в чате настроить рутину или нажмите «Новая рутина».",
                zh: "在聊天中让\(botName)设置例行任务，或点击“新建例行任务”开始。")
        }
        return BotL10n.text(
            locale, en: english, de: "Bitte \(botName) im Chat, eine Routine einzurichten.",
            es: "Pide a \(botName) en el chat que configure una rutina.",
            fr: "Demandez à \(botName) dans le chat de configurer une routine.",
            ja: "チャットで\(botName)にルーティンの設定を依頼してください。", ko: "채팅에서 \(botName)에게 루틴 설정을 요청해 보세요.",
            ptBR: "Peça a \(botName) no chat para configurar uma rotina.",
            ru: "Попросите \(botName) в чате настроить рутину.", zh: "在聊天中让\(botName)设置例行任务。")
    }

    public static func routinesOffline(botName: String, locale: Locale) -> String {
        BotL10n.text(
            locale, en: GoatBotRoutineCopy.offline(botName: botName),
            de: "Routinen sind nicht verfügbar, solange \(botName) offline ist.",
            es: "Las rutinas no están disponibles mientras \(botName) esté sin conexión.",
            fr: "Les routines sont indisponibles tant que \(botName) est hors ligne.",
            ja: "\(botName)がオフラインのため、ルーティンを確認できません。", ko: "\(botName)이(가) 오프라인이라 루틴을 확인할 수 없습니다.",
            ptBR: "As rotinas ficam indisponíveis enquanto \(botName) estiver off-line.",
            ru: "Рутины недоступны, пока \(botName) не в сети.", zh: "\(botName)离线时无法查看例行任务。")
    }

    public static func routinesFootnote(writeRequired: Bool, locale: Locale) -> String {
        if writeRequired {
            return BotL10n.text(
                locale, en: GoatBotRoutineCrudCopy.settingsWriteRequired,
                de: "Auf diesem Gerät ist die Schreibberechtigung für Einstellungen erforderlich.",
                es: "Este dispositivo necesita permiso de escritura en los ajustes.",
                fr: "L’autorisation de modifier les réglages est requise sur cet appareil.",
                ja: "このデバイスでは設定の書き込み権限が必要です。", ko: "이 기기에서 루틴을 변경하려면 설정 쓰기 권한이 필요합니다.",
                ptBR: "Este dispositivo precisa de permissão para alterar os ajustes.",
                ru: "На этом устройстве требуется разрешение на изменение настроек.", zh: "此设备需要设置写入权限。")
        }
        return BotL10n.text(
            locale, en: GoatBotRoutineCopy.footnote, de: "Routinen kannst du am Desktop bearbeiten oder löschen.",
            es: "Edita o elimina rutinas desde el escritorio.",
            fr: "Modifiez ou supprimez les routines sur ordinateur.", ja: "ルーティンの編集と削除はデスクトップで行えます。",
            ko: "루틴 편집 및 삭제는 데스크톱에서 할 수 있습니다.", ptBR: "Edite ou exclua rotinas no computador.",
            ru: "Изменить или удалить рутины можно на компьютере.", zh: "可在桌面端编辑或删除例行任务。")
    }
}
