import Foundation

/// Read receipt, step states, spoken switch values, Slack buttons, run end and file preview copy.
extension BotL10n {
    static func chatReadReceiptLine(_ time: String, _ l: Locale) -> String {
        text(
            l, en: "Read · \(time)", de: "Gelesen · \(time)", es: "Leído · \(time)", fr: "Lu · \(time)", ja: "既読 · \(time)",
            ko: "읽음 · \(time)", ptBR: "Lida · \(time)", ru: "Прочитано · \(time)", zh: "已读 · \(time)"
        )
    }

    static func chatStepRunningState(_ l: Locale) -> String {
        text(
            l, en: "running", de: "läuft", es: "en curso", fr: "en cours", ja: "実行中", ko: "실행 중", ptBR: "em andamento",
            ru: "выполняется", zh: "运行中"
        )
    }

    static func chatStepFailedState(_ l: Locale) -> String {
        text(
            l, en: "failed", de: "fehlgeschlagen", es: "con error", fr: "échec", ja: "失敗", ko: "실패", ptBR: "com falha",
            ru: "ошибка", zh: "失败"
        )
    }

    static func chatStepsFailedCount(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "\(count) failed", de: "fehlgeschlagen: \(count)", es: "con error: \(count)", fr: "échecs : \(count)",
            ja: "失敗: \(count)", ko: "\(count)개 실패", ptBR: "com falha: \(count)", ru: "с ошибкой: \(count)",
            zh: "失败：\(count)"
        )
    }

    static func chatStepsExpandHint(_ l: Locale) -> String {
        text(
            l, en: "Expands steps", de: "Klappt die Schritte aus", es: "Despliega los pasos", fr: "Développe les étapes",
            ja: "ステップを展開します", ko: "단계를 펼칩니다", ptBR: "Expande as etapas", ru: "Разворачивает шаги", zh: "展开步骤"
        )
    }

    static func chatStepsCollapseHint(_ l: Locale) -> String {
        text(
            l, en: "Collapses steps", de: "Klappt die Schritte ein", es: "Contrae los pasos", fr: "Réduit les étapes",
            ja: "ステップを折りたたみます", ko: "단계를 접습니다", ptBR: "Recolhe as etapas", ru: "Сворачивает шаги", zh: "收起步骤"
        )
    }

    static func chatSwitchOn(_ l: Locale) -> String {
        text(
            l, en: "On", de: "Ein", es: "Activado", fr: "Activé", ja: "オン", ko: "켬", ptBR: "Ativado", ru: "Вкл.", zh: "开"
        )
    }

    static func chatSwitchOff(_ l: Locale) -> String {
        text(
            l, en: "Off", de: "Aus", es: "Desactivado", fr: "Désactivé", ja: "オフ", ko: "끔", ptBR: "Desativado", ru: "Выкл.",
            zh: "关"
        )
    }

    static func chatManageSlack(_ l: Locale) -> String {
        text(
            l, en: "Manage Slack", de: "Slack verwalten", es: "Gestionar Slack", fr: "Gérer Slack", ja: "Slack を管理",
            ko: "Slack 관리", ptBR: "Gerenciar Slack", ru: "Управление Slack", zh: "管理 Slack"
        )
    }

    static func chatConnectSlack(_ l: Locale) -> String {
        text(
            l, en: "Connect Slack", de: "Slack verbinden", es: "Conectar Slack", fr: "Connecter Slack", ja: "Slack を接続",
            ko: "Slack 연결", ptBR: "Conectar Slack", ru: "Подключить Slack", zh: "连接 Slack"
        )
    }

    static func chatRunFinished(_ time: String, _ l: Locale) -> String {
        text(
            l, en: "finished \(time)", de: "beendet \(time)", es: "finalizada \(time)", fr: "terminée \(time)",
            ja: "\(time) に終了", ko: "\(time) 종료", ptBR: "concluída \(time)", ru: "завершено \(time)", zh: "\(time) 结束"
        )
    }

    static func chatPreviewUnavailable(_ l: Locale) -> String {
        text(
            l, en: "Preview unavailable.", de: "Vorschau nicht verfügbar.", es: "Vista previa no disponible.",
            fr: "Aperçu indisponible.", ja: "プレビューを表示できません。", ko: "미리보기를 사용할 수 없습니다.", ptBR: "Prévia indisponível.",
            ru: "Предпросмотр недоступен.", zh: "无法预览。"
        )
    }

    /// detail is the size in brackets with its own leading space, or empty.
    static func chatPreviewTooLarge(_ detail: String, _ l: Locale) -> String {
        text(
            l, en: "File is too large to preview inline\(detail).", de: "Die Datei ist zu groß für die Vorschau\(detail).",
            es: "El archivo es demasiado grande para la vista previa\(detail).",
            fr: "Le fichier est trop volumineux pour l’aperçu\(detail).", ja: "ファイルが大きすぎるためプレビューできません\(detail)。",
            ko: "파일이 너무 커서 미리 볼 수 없습니다\(detail).", ptBR: "O arquivo é grande demais para a prévia\(detail).",
            ru: "Файл слишком большой для предпросмотра\(detail).", zh: "文件过大，无法预览\(detail)。"
        )
    }

    static func chatPreviewFileGone(_ l: Locale) -> String {
        text(
            l, en: "File is no longer available on the computer.",
            de: "Die Datei ist auf dem Computer nicht mehr verfügbar.", es: "El archivo ya no está disponible en el equipo.",
            fr: "Le fichier n’est plus disponible sur l’ordinateur.", ja: "このファイルはコンピューター上で利用できなくなりました。",
            ko: "컴퓨터에서 더 이상 파일을 사용할 수 없습니다.", ptBR: "O arquivo não está mais disponível no computador.",
            ru: "Файл больше не доступен на компьютере.", zh: "该文件在电脑上已不可用。"
        )
    }

    static func chatPreviewUnsupportedType(_ l: Locale) -> String {
        text(
            l, en: "Preview unavailable for this file type.", de: "Für diesen Dateityp ist keine Vorschau verfügbar.",
            es: "No hay vista previa para este tipo de archivo.", fr: "Aucun aperçu pour ce type de fichier.",
            ja: "この種類のファイルはプレビューできません。", ko: "이 파일 형식은 미리 볼 수 없습니다.", ptBR: "Não há prévia para este tipo de arquivo.",
            ru: "Для этого типа файлов предпросмотр недоступен.", zh: "无法预览此类型的文件。"
        )
    }
}
