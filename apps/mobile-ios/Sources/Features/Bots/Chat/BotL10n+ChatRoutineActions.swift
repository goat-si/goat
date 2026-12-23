import Foundation

/// Routine confirmations, webhook notes, failures and check-in labels.
extension BotL10n {
    static func chatRunConfirmTitle(_ machine: String, _ l: Locale) -> String {
        text(
            l, en: "Run routine on \(machine)?", de: "Routine auf \(machine) ausführen?",
            es: "¿Ejecutar la rutina en \(machine)?", fr: "Exécuter la routine sur \(machine) ?",
            ja: "\(machine) でルーティンを実行しますか？", ko: "\(machine)에서 루틴을 실행할까요?", ptBR: "Executar a rotina em \(machine)?",
            ru: "Запустить рутину на \(machine)?", zh: "要在 \(machine) 上运行例行任务吗？"
        )
    }

    static func chatRunConfirmMessage(_ routine: String, _ machine: String, _ l: Locale) -> String {
        text(
            l, en: "Start “\(routine)” now on \(machine)?", de: "„\(routine)“ jetzt auf \(machine) starten?",
            es: "¿Iniciar ahora «\(routine)» en \(machine)?", fr: "Lancer « \(routine) » maintenant sur \(machine) ?",
            ja: "\(machine) で「\(routine)」を今すぐ開始しますか？", ko: "지금 \(machine)에서 “\(routine)” 루틴을 시작할까요?",
            ptBR: "Iniciar “\(routine)” agora em \(machine)?", ru: "Запустить «\(routine)» сейчас на \(machine)?",
            zh: "现在要在 \(machine) 上启动“\(routine)”吗？"
        )
    }

    static func chatRunConfirmAction(_ machine: String, _ l: Locale) -> String {
        text(
            l, en: "Run on \(machine)", de: "Auf \(machine) ausführen", es: "Ejecutar en \(machine)",
            fr: "Exécuter sur \(machine)", ja: "\(machine) で実行", ko: "\(machine)에서 실행", ptBR: "Executar em \(machine)",
            ru: "Запустить на \(machine)", zh: "在 \(machine) 上运行"
        )
    }

    static func chatWebhookWork(_ l: Locale) -> String {
        text(
            l, en: "Signed deliveries to the webhook URL start work in its project.",
            de: "Signierte Zustellungen an die Webhook-URL starten Arbeit im zugehörigen Projekt.",
            es: "Las entregas firmadas a la URL del webhook inician trabajo en su proyecto.",
            fr: "Les envois signés vers l’URL du webhook lancent un travail dans son projet.",
            ja: "Webhook URL への署名付き配信で、そのプロジェクトの作業が始まります。", ko: "웹훅 URL로 서명된 요청이 오면 해당 프로젝트에서 작업이 시작됩니다.",
            ptBR: "Entregas assinadas na URL do webhook iniciam trabalho no projeto dele.",
            ru: "Подписанные запросы на URL вебхука запускают работу в его проекте.", zh: "向 Webhook URL 发送签名请求会在其项目中启动工作。"
        )
    }

    static func chatWebhookRoutine(_ l: Locale) -> String {
        text(
            l, en: "Deliveries to the webhook URL start this routine.",
            de: "Zustellungen an die Webhook-URL starten diese Routine.",
            es: "Las entregas a la URL del webhook inician esta rutina.",
            fr: "Les envois vers l’URL du webhook lancent cette routine.", ja: "Webhook URL への配信でこのルーティンが始まります。",
            ko: "웹훅 URL로 요청이 오면 이 루틴이 시작됩니다.", ptBR: "Entregas na URL do webhook iniciam esta rotina.",
            ru: "Запросы на URL вебхука запускают эту рутину.", zh: "向 Webhook URL 发送请求会启动此例行任务。"
        )
    }

    static func chatWebhookResume(_ l: Locale) -> String {
        text(
            l, en: "Resume this trigger to run it on incoming deliveries.",
            de: "Setze diesen Auslöser fort, damit er bei eingehenden Zustellungen läuft.",
            es: "Reanuda este activador para ejecutarlo al recibir entregas.",
            fr: "Réactivez ce déclencheur pour l’exécuter à la réception d’envois.", ja: "このトリガーを再開すると、受信した配信で実行されます。",
            ko: "이 트리거를 다시 켜면 요청이 올 때 실행됩니다.", ptBR: "Retome este gatilho para executá-lo quando chegarem entregas.",
            ru: "Возобновите этот триггер, чтобы он запускался при входящих запросах.", zh: "恢复此触发器后，收到请求时即会运行。"
        )
    }

    static func chatWebhookManage(_ l: Locale) -> String {
        text(
            l, en: "Manage the URL and signing secret on web or desktop.",
            de: "URL und Signaturschlüssel im Web oder am Desktop verwalten.",
            es: "Gestiona la URL y el secreto de firma en la web o en el escritorio.",
            fr: "Gérez l’URL et le secret de signature sur le Web ou sur ordinateur.",
            ja: "URL と署名シークレットはウェブまたはデスクトップで管理してください。", ko: "URL과 서명 비밀 키는 웹이나 데스크톱에서 관리하세요.",
            ptBR: "Gerencie a URL e o segredo de assinatura na web ou no desktop.",
            ru: "Управляйте URL и секретом подписи в веб-версии или на компьютере.", zh: "请在网页版或桌面版中管理 URL 和签名密钥。"
        )
    }

    static func chatPauseRoutine(_ title: String, _ l: Locale) -> String {
        text(
            l, en: "Pause \(title)", de: "\(title) pausieren", es: "Pausar \(title)", fr: "Mettre \(title) en pause",
            ja: "\(title) を一時停止", ko: "\(title) 일시중지", ptBR: "Pausar \(title)", ru: "Приостановить \(title)",
            zh: "暂停 \(title)"
        )
    }

    static func chatResumeRoutine(_ title: String, _ l: Locale) -> String {
        text(
            l, en: "Resume \(title)", de: "\(title) fortsetzen", es: "Reanudar \(title)", fr: "Reprendre \(title)",
            ja: "\(title) を再開", ko: "\(title) 다시 시작", ptBR: "Retomar \(title)", ru: "Возобновить \(title)",
            zh: "恢复 \(title)"
        )
    }

    static func chatPauseRoutineFailed(_ error: String, _ l: Locale) -> String {
        text(
            l, en: "Couldn't pause this routine: \(error)", de: "Routine konnte nicht pausiert werden: \(error)",
            es: "No se pudo pausar esta rutina: \(error)", fr: "Impossible de mettre cette routine en pause : \(error)",
            ja: "このルーティンを一時停止できませんでした: \(error)", ko: "이 루틴을 일시중지하지 못했습니다: \(error)",
            ptBR: "Não foi possível pausar esta rotina: \(error)", ru: "Не удалось приостановить рутину: \(error)",
            zh: "无法暂停此例行任务：\(error)"
        )
    }

    static func chatResumeRoutineFailed(_ error: String, _ l: Locale) -> String {
        text(
            l, en: "Couldn't resume this routine: \(error)", de: "Routine konnte nicht fortgesetzt werden: \(error)",
            es: "No se pudo reanudar esta rutina: \(error)", fr: "Impossible de reprendre cette routine : \(error)",
            ja: "このルーティンを再開できませんでした: \(error)", ko: "이 루틴을 다시 시작하지 못했습니다: \(error)",
            ptBR: "Não foi possível retomar esta rotina: \(error)", ru: "Не удалось возобновить рутину: \(error)",
            zh: "无法恢复此例行任务：\(error)"
        )
    }

    static func chatRunRoutineFailed(_ error: String, _ l: Locale) -> String {
        text(
            l, en: "Couldn't run this routine: \(error)", de: "Routine konnte nicht ausgeführt werden: \(error)",
            es: "No se pudo ejecutar esta rutina: \(error)", fr: "Impossible d’exécuter cette routine : \(error)",
            ja: "このルーティンを実行できませんでした: \(error)", ko: "이 루틴을 실행하지 못했습니다: \(error)",
            ptBR: "Não foi possível executar esta rotina: \(error)", ru: "Не удалось запустить рутину: \(error)",
            zh: "无法运行此例行任务：\(error)"
        )
    }

    static func chatRecentRunsOf(_ title: String, _ l: Locale) -> String {
        text(
            l, en: "Recent runs of \(title)", de: "Letzte Ausführungen von \(title)",
            es: "Ejecuciones recientes de \(title)", fr: "Exécutions récentes de \(title)", ja: "\(title) の最近の実行",
            ko: "\(title)의 최근 실행", ptBR: "Execuções recentes de \(title)", ru: "Недавние запуски: \(title)",
            zh: "\(title) 的近期运行"
        )
    }

    static func chatCheckInTime(_ l: Locale) -> String {
        text(
            l, en: "Time", de: "Uhrzeit", es: "Hora", fr: "Heure", ja: "時刻", ko: "시간", ptBR: "Horário", ru: "Время",
            zh: "时间"
        )
    }

    static func chatCheckInTimeValue(_ time: String, _ l: Locale) -> String {
        text(
            l, en: "Check-in time, \(time)", de: "Check-in-Zeit, \(time)", es: "Hora de la revisión, \(time)",
            fr: "Heure du point, \(time)", ja: "チェックイン時刻、\(time)", ko: "체크인 시간, \(time)",
            ptBR: "Horário do check-in, \(time)", ru: "Время проверки, \(time)", zh: "查看时间，\(time)"
        )
    }

    static func chatCheckInSaveFailed(_ error: String, _ l: Locale) -> String {
        text(
            l, en: "Couldn't save the check-in: \(error)", de: "Check-in konnte nicht gespeichert werden: \(error)",
            es: "No se pudo guardar la revisión: \(error)", fr: "Impossible d’enregistrer le point : \(error)",
            ja: "チェックインを保存できませんでした: \(error)", ko: "체크인을 저장하지 못했습니다: \(error)",
            ptBR: "Não foi possível salvar o check-in: \(error)", ru: "Не удалось сохранить проверку: \(error)",
            zh: "无法保存定期查看：\(error)"
        )
    }
}
