import Foundation

/// Routine schedules, runs and relative times.
extension BotL10n {
    static func chatOnWebhook(_ l: Locale) -> String {
        text(
            l, en: "On webhook", de: "Bei Webhook", es: "Al recibir un webhook", fr: "Sur webhook", ja: "Webhook 受信時",
            ko: "웹훅 수신 시", ptBR: "Ao receber webhook", ru: "По вебхуку", zh: "收到 Webhook 时"
        )
    }

    static func chatEveryMinutes(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "Every \(value) min", de: "Alle \(value) Min.", es: "Cada \(value) min", fr: "Toutes les \(value) min",
            ja: "\(value)分ごと", ko: "\(value)분마다", ptBR: "A cada \(value) min", ru: "Каждые \(value) мин",
            zh: "每 \(value) 分钟"
        )
    }

    static func chatEverySeconds(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "Every \(value) sec", de: "Alle \(value) Sek.", es: "Cada \(value) s", fr: "Toutes les \(value) s",
            ja: "\(value)秒ごと", ko: "\(value)초마다", ptBR: "A cada \(value) s", ru: "Каждые \(value) с", zh: "每 \(value) 秒"
        )
    }

    static func chatDaily(_ l: Locale) -> String {
        text(
            l, en: "Daily", de: "Täglich", es: "A diario", fr: "Tous les jours", ja: "毎日", ko: "매일", ptBR: "Diariamente",
            ru: "Ежедневно", zh: "每天"
        )
    }

    static func chatWeekdays(_ l: Locale) -> String {
        text(
            l, en: "Weekdays", de: "Werktags", es: "Entre semana", fr: "En semaine", ja: "平日", ko: "평일", ptBR: "Dias úteis",
            ru: "По будням", zh: "工作日"
        )
    }

    static func chatScheduleAt(_ days: String, _ time: String, _ l: Locale) -> String {
        text(
            l, en: "\(days) at \(time)", de: "\(days) um \(time)", es: "\(days) a las \(time)", fr: "\(days) à \(time)",
            ja: "\(days) \(time)", ko: "\(days) \(time)", ptBR: "\(days) às \(time)", ru: "\(days) в \(time)",
            zh: "\(days) \(time)"
        )
    }

    static func chatRunDispatching(_ l: Locale) -> String {
        text(
            l, en: "Dispatching", de: "Wird übermittelt", es: "Enviando", fr: "En cours d’envoi", ja: "送信中", ko: "전달 중",
            ptBR: "Enviando", ru: "Передаётся", zh: "正在派发"
        )
    }

    static func chatRunQueued(_ l: Locale) -> String {
        text(
            l, en: "Queued", de: "Eingereiht", es: "En cola", fr: "En attente", ja: "待機中", ko: "대기 중", ptBR: "Na fila",
            ru: "В очереди", zh: "排队中"
        )
    }

    static func chatRunRunning(_ l: Locale) -> String {
        text(
            l, en: "Running", de: "Läuft", es: "En ejecución", fr: "En cours", ja: "実行中", ko: "실행 중", ptBR: "Em execução",
            ru: "Выполняется", zh: "运行中"
        )
    }

    static func chatRunCompleted(_ l: Locale) -> String {
        text(
            l, en: "Completed", de: "Abgeschlossen", es: "Completada", fr: "Terminée", ja: "完了", ko: "완료", ptBR: "Concluída",
            ru: "Завершено", zh: "已完成"
        )
    }

    static func chatRunDispatchFailed(_ l: Locale) -> String {
        text(
            l, en: "Dispatch failed", de: "Nicht übermittelt", es: "Envío fallido", fr: "Envoi échoué", ja: "送信失敗",
            ko: "전달 실패", ptBR: "Falha no envio", ru: "Не передано", zh: "派发失败"
        )
    }

    static func chatRunFailed(_ l: Locale) -> String {
        text(
            l, en: "Failed", de: "Fehlgeschlagen", es: "Fallida", fr: "Échec", ja: "失敗", ko: "실패", ptBR: "Falhou",
            ru: "Ошибка", zh: "失败"
        )
    }

    static func chatRunInterrupted(_ l: Locale) -> String {
        text(
            l, en: "Interrupted", de: "Unterbrochen", es: "Interrumpida", fr: "Interrompue", ja: "中断", ko: "중단됨",
            ptBR: "Interrompida", ru: "Прервано", zh: "已中断"
        )
    }

    static func chatRunCancelled(_ l: Locale) -> String {
        text(
            l, en: "Cancelled", de: "Abgebrochen", es: "Cancelada", fr: "Annulée", ja: "キャンセル済み", ko: "취소됨",
            ptBR: "Cancelada", ru: "Отменено", zh: "已取消"
        )
    }

    static func chatRunRolledBack(_ l: Locale) -> String {
        text(
            l, en: "Rolled back", de: "Zurückgesetzt", es: "Revertida", fr: "Rétablie", ja: "ロールバック済み", ko: "되돌려짐",
            ptBR: "Revertida", ru: "Изменения отменены", zh: "已回滚"
        )
    }

    static func chatRunUnavailable(_ l: Locale) -> String {
        text(
            l, en: "Outcome unavailable", de: "Unbekannt", es: "Resultado no disponible", fr: "Résultat indisponible",
            ja: "結果不明", ko: "결과 없음", ptBR: "Resultado indisponível", ru: "Результат недоступен", zh: "结果不可用"
        )
    }

    static func chatRunOriginSchedule(_ l: Locale) -> String {
        text(
            l, en: "Schedule", de: "Zeitplan", es: "Programación", fr: "Planification", ja: "スケジュール", ko: "예약",
            ptBR: "Agendamento", ru: "Расписание", zh: "定时"
        )
    }

    static func chatRunOriginManual(_ l: Locale) -> String {
        text(
            l, en: "Run now", de: "Manuell gestartet", es: "Ejecución manual", fr: "Lancement manuel", ja: "手動実行",
            ko: "지금 실행", ptBR: "Execução manual", ru: "Запуск вручную", zh: "手动运行"
        )
    }

    static func chatRunOriginEvent(_ l: Locale) -> String {
        text(
            l, en: "Event", de: "Ereignis", es: "Evento", fr: "Événement", ja: "イベント", ko: "이벤트", ptBR: "Evento",
            ru: "Событие", zh: "事件"
        )
    }

    static func chatRunNoUpdate(_ l: Locale) -> String {
        text(
            l, en: "no update", de: "nichts Neues", es: "sin novedades", fr: "rien de nouveau", ja: "更新なし", ko: "새 소식 없음",
            ptBR: "sem novidades", ru: "без изменений", zh: "无更新"
        )
    }

    static func chatRunAccessibleName(_ time: String, _ word: String, _ l: Locale) -> String {
        text(
            l, en: "Run on \(time), \(word)", de: "Ausführung am \(time), \(word)", es: "Ejecución del \(time), \(word)",
            fr: "Exécution du \(time), \(word)", ja: "\(time) の実行、\(word)", ko: "\(time) 실행, \(word)",
            ptBR: "Execução de \(time), \(word)", ru: "Запуск \(time), \(word)", zh: "\(time) 的运行，\(word)"
        )
    }

    static func chatRunStillRunning(_ l: Locale) -> String {
        text(
            l, en: "Still running.", de: "Läuft noch.", es: "Aún en ejecución.", fr: "Toujours en cours.", ja: "まだ実行中です。",
            ko: "아직 실행 중입니다.", ptBR: "Ainda em execução.", ru: "Ещё выполняется.", zh: "仍在运行。"
        )
    }

    static func chatRunPanelNoUpdate(_ l: Locale) -> String {
        text(
            l, en: "No update", de: "Nichts Neues", es: "Sin novedades", fr: "Rien de nouveau", ja: "更新なし", ko: "새 소식 없음",
            ptBR: "Sem novidades", ru: "Без изменений", zh: "无更新"
        )
    }

    static func chatRunDidNotReach(_ botName: String, _ l: Locale) -> String {
        text(
            l, en: "This run didn't reach \(botName).", de: "Diese Ausführung hat \(botName) nicht erreicht.",
            es: "Esta ejecución no llegó a \(botName).", fr: "Cette exécution n’a pas atteint \(botName).",
            ja: "この実行は \(botName) に届きませんでした。", ko: "이번 실행은 \(botName)에게 전달되지 않았습니다.",
            ptBR: "Esta execução não chegou a \(botName).", ru: "Этот запуск не дошёл до \(botName).",
            zh: "本次运行未送达 \(botName)。"
        )
    }

    static func chatRunNoDetails(_ l: Locale) -> String {
        text(
            l, en: "Details for this run aren't available.", de: "Für diese Ausführung sind keine Details verfügbar.",
            es: "No hay detalles de esta ejecución.", fr: "Les détails de cette exécution ne sont pas disponibles.",
            ja: "この実行の詳細は表示できません。", ko: "이번 실행의 세부 정보를 볼 수 없습니다.", ptBR: "Os detalhes desta execução não estão disponíveis.",
            ru: "Подробности этого запуска недоступны.", zh: "无法查看本次运行的详情。"
        )
    }

    static func chatRoutinePaused(_ l: Locale) -> String {
        text(
            l, en: "Paused", de: "Pausiert", es: "En pausa", fr: "En pause", ja: "一時停止中", ko: "일시중지됨", ptBR: "Pausada",
            ru: "Приостановлено", zh: "已暂停"
        )
    }

    static func chatRoutineListening(_ l: Locale) -> String {
        text(
            l, en: "Listening", de: "Empfangsbereit", es: "A la escucha", fr: "En écoute", ja: "受信待ち", ko: "대기 중",
            ptBR: "Aguardando eventos", ru: "Ожидает событий", zh: "监听中"
        )
    }

    static func chatRoutineNotScheduled(_ l: Locale) -> String {
        text(
            l, en: "Not scheduled", de: "Nicht geplant", es: "Sin programar", fr: "Non planifiée", ja: "予定なし", ko: "예약 없음",
            ptBR: "Sem agendamento", ru: "Не запланировано", zh: "未安排"
        )
    }

    static func chatRoutineDueNow(_ l: Locale) -> String {
        text(
            l, en: "Due now", de: "Gleich fällig", es: "A punto de ejecutarse", fr: "Imminente", ja: "まもなく実行", ko: "곧 실행 예정",
            ptBR: "Prestes a executar", ru: "Скоро запустится", zh: "即将运行"
        )
    }

    static func chatRoutineNextRun(_ until: String, _ l: Locale) -> String {
        text(
            l, en: "Next run \(until)", de: "Nächste Ausführung \(until)", es: "Próxima ejecución \(until)",
            fr: "Prochaine exécution \(until)", ja: "次回の実行 \(until)", ko: "다음 실행 \(until)",
            ptBR: "Próxima execução \(until)", ru: "Следующий запуск \(until)", zh: "下次运行 \(until)"
        )
    }

    static func chatRoutineNotRunYet(_ l: Locale) -> String {
        text(
            l, en: "Not run yet", de: "Noch nie ausgeführt", es: "Aún no se ha ejecutado", fr: "Pas encore exécutée",
            ja: "まだ実行されていません", ko: "아직 실행 없음", ptBR: "Ainda não executada", ru: "Ещё не запускалась", zh: "尚未运行"
        )
    }

    static func chatRoutineUnconfirmed(_ l: Locale) -> String {
        text(
            l, en: "unconfirmed", de: "unbestätigt", es: "sin confirmar", fr: "non confirmé", ja: "未確認", ko: "확인되지 않음",
            ptBR: "não confirmada", ru: "не подтверждено", zh: "未确认"
        )
    }

    static func chatRoutineNeedsAttention(_ l: Locale) -> String {
        text(
            l, en: "needs attention", de: "bitte prüfen", es: "requiere atención", fr: "à vérifier", ja: "要確認", ko: "확인 필요",
            ptBR: "requer atenção", ru: "требует внимания", zh: "需要处理"
        )
    }

    /// when starts with its own space, or is empty.
    static func chatRoutineLastRun(_ when: String, _ l: Locale) -> String {
        text(
            l, en: "Last run\(when)", de: "Letzte Ausführung\(when)", es: "Última ejecución\(when)",
            fr: "Dernière exécution\(when)", ja: "前回の実行\(when)", ko: "마지막 실행\(when)", ptBR: "Última execução\(when)",
            ru: "Последний запуск\(when)", zh: "上次运行\(when)"
        )
    }

    static func chatUntilUnderMinute(_ l: Locale) -> String {
        text(
            l, en: "in under a minute", de: "in weniger als 1 Min.", es: "en menos de un minuto",
            fr: "dans moins d’une minute", ja: "1分以内", ko: "1분 이내", ptBR: "em menos de um minuto",
            ru: "меньше чем через минуту", zh: "不到 1 分钟后"
        )
    }

    static func chatUntilMinutes(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "in \(value)m", de: "in \(value) Min.", es: "en \(value) min", fr: "dans \(value) min", ja: "\(value)分後",
            ko: "\(value)분 후", ptBR: "em \(value) min", ru: "через \(value) мин", zh: "\(value) 分钟后"
        )
    }

    static func chatUntilHours(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "in \(value)h", de: "in \(value) Std.", es: "en \(value) h", fr: "dans \(value) h", ja: "\(value)時間後",
            ko: "\(value)시간 후", ptBR: "em \(value) h", ru: "через \(value) ч", zh: "\(value) 小时后"
        )
    }

    static func chatUntilDays(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "in \(value)d", de: "in \(value) T.", es: "en \(value) d", fr: "dans \(value) j", ja: "\(value)日後",
            ko: "\(value)일 후", ptBR: "em \(value) d", ru: "через \(value) дн.", zh: "\(value) 天后"
        )
    }

    static func chatAgoJustNow(_ l: Locale) -> String {
        text(
            l, en: "just now", de: "gerade eben", es: "ahora mismo", fr: "à l’instant", ja: "たった今", ko: "방금 전",
            ptBR: "agora mesmo", ru: "только что", zh: "刚刚"
        )
    }

    static func chatAgoMinutes(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "\(value)m ago", de: "vor \(value) Min.", es: "hace \(value) min", fr: "il y a \(value) min",
            ja: "\(value)分前", ko: "\(value)분 전", ptBR: "há \(value) min", ru: "\(value) мин назад", zh: "\(value) 分钟前"
        )
    }

    static func chatAgoHours(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "\(value)h ago", de: "vor \(value) Std.", es: "hace \(value) h", fr: "il y a \(value) h",
            ja: "\(value)時間前", ko: "\(value)시간 전", ptBR: "há \(value) h", ru: "\(value) ч назад", zh: "\(value) 小时前"
        )
    }

    static func chatAgoDays(_ value: Int, _ l: Locale) -> String {
        text(
            l, en: "\(value)d ago", de: "vor \(value) T.", es: "hace \(value) d", fr: "il y a \(value) j", ja: "\(value)日前",
            ko: "\(value)일 전", ptBR: "há \(value) d", ru: "\(value) дн. назад", zh: "\(value) 天前"
        )
    }
}
