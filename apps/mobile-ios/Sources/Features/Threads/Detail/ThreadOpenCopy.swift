import Foundation

/// The words of a thread that is opening, in the app's nine languages. RPC names, codes and times stay in `ThreadOpenFailure.details`.
struct ThreadOpenCopy {
    let machine: String?
    let locale: Locale

    init(machine: String?, locale: Locale) {
        let trimmed = machine?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.machine = trimmed.isEmpty ? nil : trimmed
        self.locale = locale
    }

    /// The machine inside a sentence.
    private var named: String {
        machine ?? BotL10n.text(
            locale, en: "the computer", de: "der Computer", es: "el ordenador", fr: "l'ordinateur", ja: "コンピューター", ko: "컴퓨터",
            ptBR: "o computador", ru: "компьютер", zh: "电脑"
        )
    }

    /// The machine at the start of a sentence.
    private var leading: String { machine ?? named.prefix(1).localizedUppercase + named.dropFirst() }

    /// German puts the machine in the dative after "mit", "bei" and "von".
    private var namedDative: String { machine ?? "dem Computer" }

    // MARK: Title and subtitle

    var untitled: String { GoatL10n.string(.paletteUntitledThread, locale: locale) }

    var loading: String {
        BotL10n.text(
            locale, en: "Loading messages…", de: "Nachrichten werden geladen…", es: "Cargando mensajes…", fr: "Chargement des messages…",
            ja: "メッセージを読み込み中…", ko: "메시지 불러오는 중…", ptBR: "Carregando mensagens…", ru: "Загрузка сообщений…", zh: "正在加载消息…"
        )
    }

    var syncing: String {
        BotL10n.text(
            locale, en: "Syncing messages…", de: "Nachrichten werden synchronisiert…", es: "Sincronizando mensajes…",
            fr: "Synchronisation des messages…", ja: "メッセージを同期中…", ko: "메시지 동기화 중…", ptBR: "Sincronizando mensagens…",
            ru: "Синхронизация сообщений…", zh: "正在同步消息…"
        )
    }

    var slow: String {
        BotL10n.text(
            locale, en: "Slow connection", de: "Langsame Verbindung", es: "Conexión lenta", fr: "Connexion lente", ja: "接続が遅い",
            ko: "연결 느림", ptBR: "Conexão lenta", ru: "Медленное соединение", zh: "连接缓慢"
        )
    }

    var offlineSubtitle: String {
        "\(leading) · " + BotL10n.text(
            locale, en: "Offline", de: "Offline", es: "Sin conexión", fr: "Hors ligne", ja: "オフライン", ko: "오프라인", ptBR: "Offline",
            ru: "Не в сети", zh: "离线"
        )
    }

    var reconnecting: String {
        BotL10n.text(
            locale, en: "Reconnecting…", de: "Verbindung wird wiederhergestellt…", es: "Reconectando…", fr: "Reconnexion…", ja: "再接続中…",
            ko: "다시 연결 중…", ptBR: "Reconectando…", ru: "Переподключение…", zh: "正在重新连接…"
        )
    }

    // MARK: Row and skeleton

    var offline: String {
        BotL10n.text(
            locale, en: "Offline", de: "Offline", es: "Sin conexión", fr: "Hors ligne", ja: "オフライン", ko: "오프라인", ptBR: "Offline",
            ru: "Не в сети", zh: "离线"
        )
    }

    /// The phone itself has no network, so no computer is to blame.
    var phoneOffline: String {
        BotL10n.text(
            locale, en: "This device is offline", de: "Dieses Gerät ist offline", es: "Este dispositivo está sin conexión",
            fr: "Cet appareil est hors ligne", ja: "このデバイスはオフラインです", ko: "이 기기가 오프라인입니다", ptBR: "Este dispositivo está offline",
            ru: "Это устройство не в сети", zh: "此设备已离线"
        )
    }

    var unreachable: String {
        BotL10n.text(
            locale, en: "\(leading) is asleep or unreachable", de: "\(leading) schläft oder ist nicht erreichbar",
            es: "\(leading) está en reposo o no responde", fr: "\(leading) est en veille ou injoignable",
            ja: "\(leading)はスリープ中か、接続できません", ko: "\(leading): 잠자기 상태이거나 연결할 수 없음",
            ptBR: "\(leading) está em repouso ou inacessível", ru: "\(leading): спящий режим или нет связи", zh: "\(leading)处于睡眠状态或无法连接"
        )
    }

    var savedKept: String {
        BotL10n.text(
            locale, en: "Saved messages are kept", de: "Gespeicherte Nachrichten bleiben erhalten", es: "Los mensajes guardados se conservan",
            fr: "Les messages enregistrés sont conservés", ja: "保存済みのメッセージは残ります", ko: "저장된 메시지는 그대로 있습니다",
            ptBR: "As mensagens salvas são mantidas", ru: "Сохранённые сообщения остаются", zh: "已保存的消息会保留"
        )
    }

    var tryNow: String {
        BotL10n.text(
            locale, en: "Try now", de: "Jetzt versuchen", es: "Probar ahora", fr: "Essayer", ja: "今すぐ試す", ko: "지금 시도",
            ptBR: "Tentar agora", ru: "Повторить", zh: "立即重试"
        )
    }

    var tryNowLabel: String {
        BotL10n.text(
            locale, en: "Try to reconnect now", de: "Jetzt erneut verbinden", es: "Intentar reconectar ahora", fr: "Essayer de se reconnecter",
            ja: "今すぐ再接続を試す", ko: "지금 다시 연결 시도", ptBR: "Tentar reconectar agora", ru: "Переподключиться сейчас", zh: "立即尝试重新连接"
        )
    }

    var slowSkeleton: String {
        BotL10n.text(
            locale, en: "Slow connection. Still loading.", de: "Langsame Verbindung. Es wird weiter geladen.",
            es: "Conexión lenta. Sigue cargando.", fr: "Connexion lente. Chargement en cours.", ja: "接続が遅くなっています。読み込みを続けています。",
            ko: "연결이 느립니다. 계속 불러오는 중입니다.", ptBR: "Conexão lenta. Ainda carregando.", ru: "Медленное соединение. Загрузка продолжается.",
            zh: "连接缓慢，仍在加载。"
        )
    }

    var showingSaved: String {
        BotL10n.text(
            locale, en: "Showing saved messages", de: "Gespeicherte Nachrichten werden angezeigt", es: "Mostrando mensajes guardados",
            fr: "Messages enregistrés affichés", ja: "保存済みメッセージを表示中", ko: "저장된 메시지 표시 중", ptBR: "Mostrando mensagens salvas",
            ru: "Показаны сохранённые сообщения", zh: "正在显示已保存的消息"
        )
    }

    var couldNotUpdate: String {
        BotL10n.text(
            locale, en: "Couldn't update", de: "Aktualisierung fehlgeschlagen", es: "No se pudo actualizar", fr: "Mise à jour impossible",
            ja: "更新できませんでした", ko: "업데이트 실패", ptBR: "Não foi possível atualizar", ru: "Не удалось обновить", zh: "无法更新"
        )
    }

    var isOffline: String {
        BotL10n.text(
            locale, en: "\(leading) is offline", de: "\(leading) ist offline", es: "\(leading) está sin conexión", fr: "\(leading) est hors ligne",
            ja: "\(leading)はオフラインです", ko: "\(leading) 오프라인", ptBR: "\(leading) está offline", ru: "\(leading) не в сети", zh: "\(leading)已离线"
        )
    }

    func saved(age: String) -> String {
        BotL10n.text(
            locale, en: "Saved \(age)", de: "Gespeichert \(age)", es: "Guardado \(age)", fr: "Enregistré \(age)", ja: "\(age)に保存",
            ko: "\(age) 저장", ptBR: "Salvo \(age)", ru: "Сохранено \(age)", zh: "\(age)保存"
        )
    }

    func age(from date: Date, to now: Date) -> String {
        let minutes = Int(max(0, now.timeIntervalSince(date)) / 60)
        if minutes < 1 { return GoatL10n.isKoreanLocale(locale) ? "방금" : GoatL10n.string(.commonJustNow, locale: locale) }
        if minutes < 60 {
            return BotL10n.text(
                locale, en: "\(minutes) min ago", de: "vor \(minutes) Min.", es: "hace \(minutes) min", fr: "il y a \(minutes) min",
                ja: "\(minutes)分前", ko: "\(minutes)분 전", ptBR: "há \(minutes) min", ru: "\(minutes) мин назад", zh: "\(minutes) 分钟前"
            )
        }
        let hours = minutes / 60
        if hours < 24 {
            return BotL10n.text(
                locale, en: "\(hours) h ago", de: "vor \(hours) Std.", es: "hace \(hours) h", fr: "il y a \(hours) h",
                ja: "\(hours)時間前", ko: "\(hours)시간 전", ptBR: "há \(hours) h", ru: "\(hours) ч назад", zh: "\(hours) 小时前"
            )
        }
        let days = hours / 24
        return BotL10n.text(
            locale, en: "\(days) d ago", de: "vor \(days) T.", es: "hace \(days) d", fr: "il y a \(days) j",
            ja: "\(days)日前", ko: "\(days)일 전", ptBR: "há \(days) d", ru: "\(days) дн. назад", zh: "\(days) 天前"
        )
    }

    var reconnectingToMachine: String {
        BotL10n.text(
            locale, en: "Reconnecting to \(named)…", de: "Verbindung mit \(namedDative) wird wiederhergestellt…", es: "Reconectando con \(named)…",
            fr: "Reconnexion à \(named)…", ja: "\(named)に再接続中…", ko: "\(named)에 다시 연결 중…", ptBR: "Reconectando com \(named)…",
            ru: "Переподключение: \(named)…", zh: "正在重新连接\(named)…"
        )
    }

    var checkingRequest: String {
        BotL10n.text(
            locale, en: "Checking the latest status…", de: "Aktueller Status wird geprüft…", es: "Comprobando el estado más reciente…",
            fr: "Vérification du dernier état…", ja: "最新の状態を確認中…", ko: "최신 상태 확인 중…", ptBR: "Verificando o status mais recente…",
            ru: "Проверка текущего состояния…", zh: "正在检查最新状态…"
        )
    }

    // MARK: Failure

    var retry: String { GoatL10n.string(.actionRetry, locale: locale) }

    var retryLabel: String {
        BotL10n.text(
            locale, en: "Retry loading messages", de: "Nachrichten erneut laden", es: "Reintentar cargar los mensajes",
            fr: "Réessayer de charger les messages", ja: "メッセージを再読み込み", ko: "메시지 다시 불러오기", ptBR: "Tentar carregar as mensagens novamente",
            ru: "Повторить загрузку сообщений", zh: "重新加载消息"
        )
    }

    var copyDetails: String {
        BotL10n.text(
            locale, en: "Copy details", de: "Details kopieren", es: "Copiar detalles", fr: "Copier les détails", ja: "詳細をコピー",
            ko: "오류 정보 복사", ptBR: "Copiar detalhes", ru: "Копировать сведения", zh: "复制详细信息"
        )
    }

    var failureTitle: String {
        BotL10n.text(
            locale, en: "Couldn't load messages", de: "Nachrichten konnten nicht geladen werden", es: "No se pudieron cargar los mensajes",
            fr: "Impossible de charger les messages", ja: "メッセージを読み込めませんでした", ko: "메시지를 불러오지 못했습니다",
            ptBR: "Não foi possível carregar as mensagens", ru: "Не удалось загрузить сообщения", zh: "无法加载消息"
        )
    }

    var signInNeeded: String {
        BotL10n.text(
            locale, en: "Sign in to \(named) again.", de: "Melde dich erneut bei \(namedDative) an.", es: "Vuelve a iniciar sesión en \(named).",
            fr: "Reconnectez-vous à \(named).", ja: "\(named)にもう一度サインインしてください。", ko: "\(named)에 다시 로그인하세요.",
            ptBR: "Entre novamente em \(named).", ru: "Войдите снова: \(named).", zh: "请重新登录\(named)。"
        )
    }

    func failureMessage(_ kind: ThreadOpenFailure.Kind) -> String {
        switch kind {
        case .slow:
            BotL10n.text(
                locale, en: "The connection is slow or \(named) didn't answer.", de: "Die Verbindung ist langsam oder \(named) hat nicht geantwortet.",
                es: "La conexión es lenta o \(named) no respondió.", fr: "La connexion est lente ou \(named) n'a pas répondu.",
                ja: "接続が遅いか、\(named)から応答がありません。", ko: "연결이 느리거나 \(named)에서 응답이 없습니다.",
                ptBR: "A conexão está lenta ou \(named) não respondeu.", ru: "Соединение медленное или \(named) не отвечает.",
                zh: "连接缓慢或\(named)没有响应。"
            )
        case .offline, .unreachable:
            BotL10n.text(
                locale, en: "No saved messages on this device. They load when \(named) is back online.",
                de: "Keine gespeicherten Nachrichten auf diesem Gerät. Sie werden geladen, sobald \(named) wieder online ist.",
                es: "No hay mensajes guardados en este dispositivo. Se cargarán cuando \(named) vuelva a estar en línea.",
                fr: "Aucun message enregistré sur cet appareil. Ils se chargeront quand \(named) sera de nouveau en ligne.",
                ja: "このデバイスに保存されたメッセージはありません。\(named)がオンラインに戻ると読み込まれます。",
                ko: "이 기기에 저장된 메시지가 없습니다. \(named)에 다시 연결되면 불러옵니다.",
                ptBR: "Nenhuma mensagem salva neste dispositivo. Elas serão carregadas quando \(named) voltar a ficar online.",
                ru: "На этом устройстве нет сохранённых сообщений. Они загрузятся, когда \(named) снова будет в сети.",
                zh: "此设备上没有已保存的消息。\(named)恢复在线后将自动加载。"
            )
        case .signInRequired: signInNeeded
        case .deleted:
            BotL10n.text(
                locale, en: "This thread was deleted or is no longer available.", de: "Dieser Thread wurde gelöscht oder ist nicht mehr verfügbar.",
                es: "Este hilo se eliminó o ya no está disponible.", fr: "Ce fil a été supprimé ou n'est plus disponible.",
                ja: "このスレッドは削除されたか、利用できなくなりました。", ko: "이 스레드가 삭제되었거나 더 이상 사용할 수 없습니다.",
                ptBR: "Esta conversa foi excluída ou não está mais disponível.", ru: "Этот тред удалён или больше недоступен.",
                zh: "此线程已删除或不再可用。"
            )
        case .outdated:
            BotL10n.text(
                locale, en: "\(leading) runs an older GOAT 2. Update it to open its threads.",
                de: "\(leading) verwendet eine ältere Version von GOAT 2. Aktualisiere sie, um die Threads zu öffnen.",
                es: "\(leading) usa una versión anterior de GOAT 2. Actualízala para abrir sus hilos.",
                fr: "\(leading) utilise une ancienne version de GOAT 2. Mettez-la à jour pour ouvrir ses fils.",
                ja: "\(leading)のGOAT 2は古いバージョンです。スレッドを開くには更新してください。",
                ko: "\(leading)의 GOAT 2 버전이 오래되었습니다. 스레드를 열려면 업데이트하세요.",
                ptBR: "\(leading) usa uma versão antiga do GOAT 2. Atualize-a para abrir as conversas.",
                ru: "\(leading): установлена старая версия GOAT 2. Обновите её, чтобы открывать треды.",
                zh: "\(leading)的 GOAT 2 版本较旧。请更新后再打开其线程。"
            )
        case .hostError:
            BotL10n.text(
                locale, en: "\(leading) returned an error.", de: "\(leading) hat einen Fehler gemeldet.", es: "\(leading) devolvió un error.",
                fr: "\(leading) a renvoyé une erreur.", ja: "\(leading)でエラーが発生しました。", ko: "\(leading)에서 오류가 발생했습니다.",
                ptBR: "\(leading) retornou um erro.", ru: "Ошибка на стороне: \(named).", zh: "\(leading)返回了错误。"
            )
        }
    }

    // MARK: VoiceOver

    var announceReconnected: String {
        BotL10n.text(
            locale, en: "Connection restored", de: "Verbindung wiederhergestellt", es: "Conexión restablecida", fr: "Connexion rétablie",
            ja: "接続が回復しました", ko: "다시 연결되었습니다", ptBR: "Conexão restabelecida", ru: "Соединение восстановлено", zh: "连接已恢复"
        )
    }

    var announceLoading: String { String(loading.dropLast()) }

    var announceSlow: String {
        GoatL10n.isKoreanLocale(locale) ? "연결이 느립니다" : slow
    }

    var announceStale: String {
        GoatL10n.isKoreanLocale(locale) ? "업데이트하지 못했습니다. 저장된 메시지를 표시합니다" : "\(couldNotUpdate). \(showingSaved)"
    }

    var announceOffline: String {
        GoatL10n.isKoreanLocale(locale) ? "\(leading): 오프라인" : isOffline
    }

    var announceUpdated: String {
        BotL10n.text(
            locale, en: "Messages updated", de: "Nachrichten aktualisiert", es: "Mensajes actualizados", fr: "Messages mis à jour",
            ja: "メッセージを更新しました", ko: "메시지를 업데이트했습니다", ptBR: "Mensagens atualizadas", ru: "Сообщения обновлены", zh: "消息已更新"
        )
    }
}
