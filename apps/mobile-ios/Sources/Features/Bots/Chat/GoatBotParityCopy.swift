import Foundation

/// Copy of the Pool card, member editor, draft reply, delegated approvals, status lines and held queue, in all nine
/// languages of the app. The English is the RN app's own.
struct GoatBotParityCopy {
    let locale: Locale

    init(_ locale: Locale) { self.locale = locale }

    // MARK: Shared

    var cancel: String {
        BotL10n.text(locale, en: "Cancel", de: "Abbrechen", es: "Cancelar", fr: "Annuler",
                     ja: "キャンセル", ko: "취소", ptBR: "Cancelar", ru: "Отмена", zh: "取消")
    }
    var close: String {
        BotL10n.text(locale, en: "Close", de: "Schließen", es: "Cerrar", fr: "Fermer",
                     ja: "閉じる", ko: "닫기", ptBR: "Fechar", ru: "Закрыть", zh: "关闭")
    }
    var save: String {
        BotL10n.text(locale, en: "Save", de: "Speichern", es: "Guardar", fr: "Enregistrer",
                     ja: "保存", ko: "저장", ptBR: "Salvar", ru: "Сохранить", zh: "保存")
    }
    var saving: String {
        BotL10n.text(locale, en: "Saving…", de: "Wird gespeichert…", es: "Guardando…", fr: "Enregistrement…",
                     ja: "保存中…", ko: "저장 중…", ptBR: "Salvando…", ru: "Сохранение…", zh: "正在保存…")
    }
    var tryAgain: String {
        BotL10n.text(locale, en: "Try again", de: "Erneut versuchen", es: "Intentar de nuevo", fr: "Réessayer",
                     ja: "再試行", ko: "다시 시도", ptBR: "Tentar novamente", ru: "Попробовать снова", zh: "重试")
    }
    var dismiss: String {
        BotL10n.text(locale, en: "Dismiss", de: "Ausblenden", es: "Descartar", fr: "Ignorer",
                     ja: "閉じる", ko: "닫기", ptBR: "Dispensar", ru: "Скрыть", zh: "忽略")
    }

    // MARK: Pool primary computer (PoolPrimaryCard.tsx, PoolFailoverBanner.tsx)

    var primaryTitle: String {
        BotL10n.text(locale, en: "Primary computer", de: "Hauptcomputer", es: "Equipo principal", fr: "Ordinateur principal",
                     ja: "メインコンピューター", ko: "주 컴퓨터", ptBR: "Computador principal", ru: "Основной компьютер",
                     zh: "主电脑")
    }
    var auto: String {
        BotL10n.text(locale, en: "Auto", de: "Automatisch", es: "Automático", fr: "Auto",
                     ja: "自動", ko: "자동", ptBR: "Automático", ru: "Авто", zh: "自动")
    }
    var answeringForBot: String {
        BotL10n.text(locale,
                     en: "Answering for the main bot now",
                     de: "Antwortet gerade für den Haupt-Bot",
                     es: "Ahora responde por el bot principal",
                     fr: "Répond actuellement pour le bot principal",
                     ja: "現在メインボットとして応答中",
                     ko: "지금 메인 봇으로 응답 중",
                     ptBR: "Respondendo pelo bot principal agora",
                     ru: "Сейчас отвечает за основного бота",
                     zh: "正在代表主机器人回复")
    }
    var primaryAnswering: String {
        BotL10n.text(locale,
                     en: "Primary computer · Answering now",
                     de: "Hauptcomputer · Antwortet gerade",
                     es: "Equipo principal · Respondiendo ahora",
                     fr: "Ordinateur principal · Répond actuellement",
                     ja: "メインコンピューター · 応答中",
                     ko: "주 컴퓨터 · 지금 응답 중",
                     ptBR: "Computador principal · Respondendo agora",
                     ru: "Основной компьютер · Сейчас отвечает",
                     zh: "主电脑 · 正在回复")
    }
    var nobodyAnswers: String {
        BotL10n.text(locale,
                     en: "No computer is answering",
                     de: "Kein Computer antwortet",
                     es: "Ningún equipo está respondiendo",
                     fr: "Aucun ordinateur ne répond",
                     ja: "応答しているコンピューターがありません",
                     ko: "응답하는 컴퓨터가 없습니다",
                     ptBR: "Nenhum computador está respondendo",
                     ru: "Ни один компьютер не отвечает",
                     zh: "没有电脑在回复")
    }
    var messagesWait: String {
        BotL10n.text(locale,
                     en: "Messages wait until a computer that can answer is back",
                     de: "Nachrichten warten, bis wieder ein Computer antworten kann",
                     es: "Los mensajes esperan hasta que vuelva un equipo que pueda responder",
                     fr: "Les messages attendent le retour d’un ordinateur capable de répondre",
                     ja: "応答できるコンピューターが戻るまでメッセージは待機します",
                     ko: "응답할 수 있는 컴퓨터가 돌아올 때까지 메시지가 대기합니다",
                     ptBR: "As mensagens aguardam até que um computador capaz de responder volte",
                     ru: "Сообщения ждут, пока не вернётся компьютер, способный ответить",
                     zh: "消息会等到可回复的电脑恢复后再处理")
    }
    var unknownPrimary: String {
        BotL10n.text(locale, en: "Not known yet", de: "Noch nicht bekannt", es: "Aún no se sabe", fr: "Pas encore connu",
                     ja: "まだ不明です", ko: "아직 알 수 없음", ptBR: "Ainda não se sabe", ru: "Пока неизвестно", zh: "尚未知晓")
    }
    var primaryAsleep: String {
        BotL10n.text(locale,
                     en: "Primary computer · Asleep or offline",
                     de: "Hauptcomputer · Im Ruhezustand oder offline",
                     es: "Equipo principal · En reposo o sin conexión",
                     fr: "Ordinateur principal · En veille ou hors ligne",
                     ja: "メインコンピューター · スリープ中またはオフライン",
                     ko: "주 컴퓨터 · 잠자기 또는 오프라인",
                     ptBR: "Computador principal · Em repouso ou offline",
                     ru: "Основной компьютер · Спит или не в сети",
                     zh: "主电脑 · 睡眠或离线")
    }
    var choosePrimary: String {
        BotL10n.text(locale,
                     en: "Choose the primary computer",
                     de: "Hauptcomputer auswählen",
                     es: "Elegir el equipo principal",
                     fr: "Choisir l’ordinateur principal",
                     ja: "メインコンピューターを選択",
                     ko: "주 컴퓨터 선택",
                     ptBR: "Escolher o computador principal",
                     ru: "Выбрать основной компьютер",
                     zh: "选择主电脑")
    }
    var autoChoice: String {
        BotL10n.text(locale,
                     en: "Auto (the main bot's computer)",
                     de: "Automatisch (Computer des Haupt-Bots)",
                     es: "Automático (el equipo del bot principal)",
                     fr: "Auto (l’ordinateur du bot principal)",
                     ja: "自動（メインボットのコンピューター）",
                     ko: "자동 (메인 봇의 컴퓨터)",
                     ptBR: "Automático (o computador do bot principal)",
                     ru: "Авто (компьютер основного бота)",
                     zh: "自动（主机器人所在的电脑）")
    }
    var confirmAuto: String {
        BotL10n.text(locale,
                     en: "Go back to Auto? The main bot's computer becomes the primary computer again.",
                     de: "Zurück zu Automatisch? Der Computer des Haupt-Bots wird wieder zum Hauptcomputer.",
                     es: "¿Volver a Automático? El equipo del bot principal volverá a ser el equipo principal.",
                     fr: "Revenir en mode Auto ? L’ordinateur du bot principal redevient l’ordinateur principal.",
                     ja: "自動に戻しますか？メインボットのコンピューターが再びメインコンピューターになります。",
                     ko: "자동으로 되돌릴까요? 메인 봇의 컴퓨터가 다시 주 컴퓨터가 됩니다.",
                     ptBR: "Voltar para Automático? O computador do bot principal volta a ser o computador principal.",
                     ru: "Вернуть режим «Авто»? Компьютер основного бота снова станет основным.",
                     zh: "要恢复为自动吗？主机器人所在的电脑将重新成为主电脑。")
    }
    var switchAction: String {
        BotL10n.text(locale, en: "Switch", de: "Wechseln", es: "Cambiar", fr: "Changer",
                     ja: "切り替え", ko: "전환", ptBR: "Trocar", ru: "Переключить", zh: "切换")
    }
    var switching: String {
        BotL10n.text(locale, en: "Switching…", de: "Wird gewechselt…", es: "Cambiando…", fr: "Changement…",
                     ja: "切り替え中…", ko: "전환 중…", ptBR: "Trocando…", ru: "Переключение…", zh: "正在切换…")
    }
    var backOnAuto: String {
        BotL10n.text(locale,
                     en: "The primary computer is back on Auto.",
                     de: "Der Hauptcomputer steht wieder auf Automatisch.",
                     es: "El equipo principal vuelve a estar en Automático.",
                     fr: "L’ordinateur principal est repassé en mode Auto.",
                     ja: "メインコンピューターは自動に戻りました。",
                     ko: "주 컴퓨터가 다시 자동으로 설정되었습니다.",
                     ptBR: "O computador principal voltou para Automático.",
                     ru: "Для основного компьютера снова включён режим «Авто».",
                     zh: "主电脑已恢复为自动。")
    }
    var switchBackToAuto: String {
        BotL10n.text(locale,
                     en: "Switch back to Auto",
                     de: "Zurück zu Automatisch",
                     es: "Volver a Automático",
                     fr: "Revenir en mode Auto",
                     ja: "自動に戻す",
                     ko: "자동으로 되돌리기",
                     ptBR: "Voltar para Automático",
                     ru: "Вернуть режим «Авто»",
                     zh: "恢复为自动")
    }
    var primaryFootnote: String {
        BotL10n.text(locale,
                     en: "The primary computer answers for the main bot whenever it is awake. Another desktop stands in while it sleeps.",
                     de: "Der Hauptcomputer antwortet für den Haupt-Bot, solange er wach ist. Im Ruhezustand springt ein anderer Desktop ein.",
                     es: "El equipo principal responde por el bot principal mientras está activo. Otro equipo de escritorio lo sustituye mientras está en reposo.",
                     fr: "L’ordinateur principal répond pour le bot principal tant qu’il est actif. Un autre ordinateur de bureau prend le relais pendant sa veille.",
                     ja: "メインコンピューターは起動している間、メインボットとして応答します。スリープ中は別のデスクトップが代わりを務めます。",
                     ko: "주 컴퓨터는 켜져 있는 동안 메인 봇으로 응답합니다. 잠자는 동안에는 다른 데스크톱이 대신합니다.",
                     ptBR: "O computador principal responde pelo bot principal enquanto está ativo. Outro desktop assume enquanto ele está em repouso.",
                     ru: "Пока основной компьютер не спит, он отвечает за основного бота. Во время сна его заменяет другой настольный компьютер.",
                     zh: "主电脑处于唤醒状态时代表主机器人回复。它睡眠期间由另一台桌面电脑代替。")
    }
    func autoWith(_ name: String) -> String {
        BotL10n.text(locale, en: "Auto · \(name)", de: "Automatisch · \(name)", es: "Automático · \(name)",
                     fr: "Auto · \(name)", ja: "自動 · \(name)", ko: "자동 · \(name)", ptBR: "Automático · \(name)",
                     ru: "Авто · \(name)", zh: "自动 · \(name)")
    }
    var automaticHub: String {
        BotL10n.text(locale, en: "Automatic Hub", de: "Automatischer Hub", es: "Hub automático", fr: "Hub automatique",
                     ja: "自動ハブ", ko: "자동 허브", ptBR: "Hub automático", ru: "Автоматический хаб", zh: "自动中枢")
    }
    var automaticHubFootnote: String {
        BotL10n.text(locale,
                     en: "GOAT picks the Hub by itself. To move it, open Machines.",
                     de: "GOAT wählt den Hub selbst aus. Zum Verschieben „Computer“ öffnen.",
                     es: "GOAT elige el Hub por sí solo. Para moverlo, abre Equipos.",
                     fr: "GOAT choisit le Hub tout seul. Pour le déplacer, ouvrez Ordinateurs.",
                     ja: "ハブは GOAT が自動で選びます。移動するにはコンピューター画面を開いてください。",
                     ko: "GOAT이 허브를 자동으로 정합니다. 옮기려면 컴퓨터 화면을 여세요.",
                     ptBR: "O GOAT escolhe o Hub sozinho. Para movê-lo, abra Computadores.",
                     ru: "GOAT сам выбирает хаб. Чтобы перенести его, откройте «Компьютеры».",
                     zh: "GOAT 会自动选择中枢。如需移动，请打开“电脑”。")
    }
    func confirmPrimary(_ name: String) -> String {
        BotL10n.text(locale,
                     en: "Make \(name) the primary computer? It answers for the main bot whenever it is awake.",
                     de: "\(name) zum Hauptcomputer machen? Er antwortet für den Haupt-Bot, solange er wach ist.",
                     es: "¿Usar \(name) como equipo principal? Responderá por el bot principal mientras esté activo.",
                     fr: "Définir \(name) comme ordinateur principal ? Il répond pour le bot principal tant qu’il est actif.",
                     ja: "\(name) をメインコンピューターにしますか？起動している間、メインボットとして応答します。",
                     ko: "\(name)을(를) 주 컴퓨터로 설정할까요? 켜져 있는 동안 메인 봇으로 응답합니다.",
                     ptBR: "Tornar \(name) o computador principal? Ele responde pelo bot principal enquanto está ativo.",
                     ru: "Сделать \(name) основным компьютером? Пока он не спит, он отвечает за основного бота.",
                     zh: "要将 \(name) 设为主电脑吗？它处于唤醒状态时会代表主机器人回复。")
    }
    func nowPrimary(_ name: String) -> String {
        BotL10n.text(locale,
                     en: "\(name) is now the primary computer.",
                     de: "\(name) ist jetzt der Hauptcomputer.",
                     es: "\(name) es ahora el equipo principal.",
                     fr: "\(name) est désormais l’ordinateur principal.",
                     ja: "\(name) がメインコンピューターになりました。",
                     ko: "이제 \(name)이(가) 주 컴퓨터입니다.",
                     ptBR: "\(name) agora é o computador principal.",
                     ru: "Теперь основной компьютер — \(name).",
                     zh: "\(name) 现在是主电脑。")
    }
    func switchBack(_ name: String) -> String {
        BotL10n.text(locale, en: "Switch back to \(name)", de: "Zurück zu \(name)", es: "Volver a \(name)",
                     fr: "Revenir à \(name)", ja: "\(name) に戻す", ko: "\(name)(으)로 되돌리기",
                     ptBR: "Voltar para \(name)", ru: "Вернуться на \(name)", zh: "切回 \(name)")
    }
    func switchFailed(_ reason: String?) -> String {
        guard let reason, !reason.isEmpty else {
            return BotL10n.text(locale,
                                en: "Could not switch the primary computer.",
                                de: "Der Hauptcomputer konnte nicht gewechselt werden.",
                                es: "No se pudo cambiar el equipo principal.",
                                fr: "Impossible de changer d’ordinateur principal.",
                                ja: "メインコンピューターを切り替えられませんでした。",
                                ko: "주 컴퓨터를 전환하지 못했습니다.",
                                ptBR: "Não foi possível trocar o computador principal.",
                                ru: "Не удалось переключить основной компьютер.",
                                zh: "无法切换主电脑。")
        }
        return BotL10n.text(locale,
                            en: "Could not switch the primary computer: \(reason)",
                            de: "Der Hauptcomputer konnte nicht gewechselt werden: \(reason)",
                            es: "No se pudo cambiar el equipo principal: \(reason)",
                            fr: "Impossible de changer d’ordinateur principal : \(reason)",
                            ja: "メインコンピューターを切り替えられませんでした: \(reason)",
                            ko: "주 컴퓨터를 전환하지 못했습니다: \(reason)",
                            ptBR: "Não foi possível trocar o computador principal: \(reason)",
                            ru: "Не удалось переключить основной компьютер: \(reason)",
                            zh: "无法切换主电脑：\(reason)")
    }
    func choice(_ machine: GoatBotPoolMachine, isThisComputer: Bool) -> String {
        if isThisComputer {
            return BotL10n.text(locale,
                                en: "\(machine.name) (this computer)",
                                de: "\(machine.name) (dieser Computer)",
                                es: "\(machine.name) (este equipo)",
                                fr: "\(machine.name) (cet ordinateur)",
                                ja: "\(machine.name)（このコンピューター）",
                                ko: "\(machine.name) (이 컴퓨터)",
                                ptBR: "\(machine.name) (este computador)",
                                ru: "\(machine.name) (этот компьютер)",
                                zh: "\(machine.name)（此电脑）")
        }
        if machine.isOnline { return machine.name }
        return BotL10n.text(locale,
                            en: "\(machine.name) (asleep or offline)",
                            de: "\(machine.name) (im Ruhezustand oder offline)",
                            es: "\(machine.name) (en reposo o sin conexión)",
                            fr: "\(machine.name) (en veille ou hors ligne)",
                            ja: "\(machine.name)（スリープ中またはオフライン）",
                            ko: "\(machine.name) (잠자기 또는 오프라인)",
                            ptBR: "\(machine.name) (em repouso ou offline)",
                            ru: "\(machine.name) (спит или не в сети)",
                            zh: "\(machine.name)（睡眠或离线）")
    }
    func failover(sleeping: String, answering: String?) -> String {
        guard let answering else {
            return BotL10n.text(locale,
                                en: "\(sleeping) is asleep or offline, and no computer that can answer for the main bot is online. Messages wait until it is back.",
                                de: "\(sleeping) ist im Ruhezustand oder offline, und kein Computer, der für den Haupt-Bot antworten kann, ist online. Nachrichten warten bis zur Rückkehr.",
                                es: "\(sleeping) está en reposo o sin conexión y no hay ningún equipo en línea que pueda responder por el bot principal. Los mensajes esperan hasta que vuelva.",
                                fr: "\(sleeping) est en veille ou hors ligne, et aucun ordinateur capable de répondre pour le bot principal n’est en ligne. Les messages attendent son retour.",
                                ja: "\(sleeping) はスリープ中またはオフラインで、メインボットとして応答できるオンラインのコンピューターがありません。戻るまでメッセージは待機します。",
                                ko: "\(sleeping)이(가) 잠자기 또는 오프라인 상태이고, 대신 응답할 컴퓨터가 없습니다. 돌아올 때까지 메시지가 대기합니다.",
                                ptBR: "\(sleeping) está em repouso ou offline, e nenhum computador que possa responder pelo bot principal está online. As mensagens aguardam até ele voltar.",
                                ru: "\(sleeping) спит или не в сети, и в сети нет компьютера, способного отвечать за основного бота. Сообщения ждут его возвращения.",
                                zh: "\(sleeping) 处于睡眠或离线状态，且没有可代表主机器人回复的在线电脑。消息会等到它恢复后再处理。")
        }
        return BotL10n.text(locale,
                            en: "\(sleeping) is asleep or offline. \(answering) answers for the main bot meanwhile.",
                            de: "\(sleeping) ist im Ruhezustand oder offline. Solange antwortet \(answering) für den Haupt-Bot.",
                            es: "\(sleeping) está en reposo o sin conexión. Mientras tanto, \(answering) responde por el bot principal.",
                            fr: "\(sleeping) est en veille ou hors ligne. En attendant, \(answering) répond pour le bot principal.",
                            ja: "\(sleeping) はスリープ中またはオフラインです。その間は \(answering) がメインボットとして応答します。",
                            ko: "\(sleeping)이(가) 잠자기 또는 오프라인 상태입니다. 그동안 \(answering)이(가) 메인 봇으로 응답합니다.",
                            ptBR: "\(sleeping) está em repouso ou offline. Enquanto isso, \(answering) responde pelo bot principal.",
                            ru: "\(sleeping) спит или не в сети. Пока за основного бота отвечает \(answering).",
                            zh: "\(sleeping) 处于睡眠或离线状态。期间由 \(answering) 代表主机器人回复。")
    }
    var dismissNotice: String {
        BotL10n.text(locale, en: "Dismiss this notice", de: "Diesen Hinweis ausblenden", es: "Descartar este aviso",
                     fr: "Ignorer cet avis", ja: "この通知を閉じる", ko: "이 알림 닫기", ptBR: "Dispensar este aviso",
                     ru: "Скрыть это уведомление", zh: "忽略此通知")
    }
}
