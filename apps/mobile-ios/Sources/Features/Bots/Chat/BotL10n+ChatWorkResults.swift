import Foundation

/// Words for the results of a bot's work and for a run that failed.
extension BotL10n {
    static func chatWorkOutcome(_ outcome: GoatBotWorkResult.Outcome, _ l: Locale) -> String {
        switch outcome {
        case .completed:
            text(l, en: "Done", de: "Fertig", es: "Listo", fr: "Terminé", ja: "完了", ko: "완료", ptBR: "Concluído", ru: "Готово", zh: "已完成")
        case .failed:
            text(l, en: "Failed", de: "Fehlgeschlagen", es: "Error", fr: "Échec", ja: "失敗", ko: "실패", ptBR: "Falhou", ru: "Ошибка", zh: "失败")
        case .stopped:
            text(l, en: "Stopped", de: "Gestoppt", es: "Detenido", fr: "Arrêté", ja: "停止", ko: "중지됨", ptBR: "Interrompido",
                 ru: "Остановлено", zh: "已停止")
        case .ended:
            text(l, en: "Ended", de: "Beendet", es: "Finalizado", fr: "Fini", ja: "終了", ko: "종료됨", ptBR: "Encerrado", ru: "Завершено",
                 zh: "已结束")
        }
    }

    static func chatWorkDoneCount(_ count: Int, _ l: Locale) -> String {
        text(l, en: "\(count) tasks done", de: "\(count) Aufgaben fertig", es: "\(count) tareas listas", fr: "\(count) tâches terminées",
             ja: "\(count)件の作業が完了", ko: "작업 \(count)개 완료", ptBR: "\(count) tarefas concluídas", ru: "Готово задач: \(count)",
             zh: "\(count) 个任务已完成")
    }

    /// Results of which not all are done.
    static func chatWorkEndedCount(_ count: Int, _ l: Locale) -> String {
        text(l, en: "\(count) tasks ended", de: "\(count) Aufgaben beendet", es: "\(count) tareas finalizadas", fr: "\(count) tâches finies",
             ja: "\(count)件の作業が終了", ko: "작업 \(count)개 종료", ptBR: "\(count) tarefas encerradas", ru: "Завершено задач: \(count)",
             zh: "\(count) 个任务已结束")
    }

    static func chatWorkFailedCount(_ count: Int, _ l: Locale) -> String {
        text(l, en: "\(count) failed", de: "\(count) fehlgeschlagen", es: "\(count) con error", fr: "\(count) en échec", ja: "\(count)件失敗",
             ko: "\(count)개 실패", ptBR: "\(count) com falha", ru: "с ошибкой: \(count)", zh: "\(count) 个失败")
    }

    static func chatWorkNoReport(_ l: Locale) -> String {
        text(l, en: "It left no report.", de: "Es gibt keinen Bericht.", es: "No dejó ningún informe.", fr: "Aucun rapport n’a été laissé.",
             ja: "報告はありません。", ko: "남긴 보고가 없습니다.", ptBR: "Nenhum relatório foi deixado.", ru: "Отчёта нет.", zh: "没有留下报告。")
    }

    static func chatWorkEarlier(_ l: Locale) -> String {
        text(l, en: "Earlier result", de: "Früheres Ergebnis", es: "Resultado anterior", fr: "Résultat précédent", ja: "以前の結果",
             ko: "이전 결과", ptBR: "Resultado anterior", ru: "Предыдущий результат", zh: "较早的结果")
    }

    static func chatWorkOpenRoutines(_ l: Locale) -> String {
        text(l, en: "Open routines", de: "Routinen öffnen", es: "Abrir rutinas", fr: "Ouvrir les routines", ja: "ルーティンを開く",
             ko: "루틴 열기", ptBR: "Abrir rotinas", ru: "Открыть регулярные задачи", zh: "打开例行任务")
    }

    static func chatDetails(_ l: Locale) -> String {
        text(l, en: "Details", de: "Details", es: "Detalles", fr: "Détails", ja: "詳細", ko: "자세히", ptBR: "Detalhes", ru: "Подробнее", zh: "详情")
    }

    static func chatErrorOther(_ l: Locale) -> String {
        text(l, en: "Something went wrong, so the bot could not finish.", de: "Ein Fehler ist aufgetreten, deshalb konnte der Bot nicht fertig werden.",
             es: "Algo salió mal y el bot no pudo terminar.", fr: "Un problème est survenu et le bot n’a pas pu terminer.",
             ja: "問題が発生したため、ボットは最後まで完了できませんでした。", ko: "문제가 생겨 봇이 작업을 끝내지 못했습니다.",
             ptBR: "Algo deu errado e o bot não conseguiu terminar.", ru: "Произошла ошибка, и бот не смог закончить.", zh: "出现问题，机器人未能完成。")
    }

    static func chatErrorLimit(_ l: Locale) -> String {
        text(l, en: "The model’s usage limit was reached, so the bot could not finish.",
             de: "Das Nutzungslimit des Modells ist erreicht, deshalb konnte der Bot nicht fertig werden.",
             es: "Se alcanzó el límite de uso del modelo y el bot no pudo terminar.",
             fr: "La limite d’utilisation du modèle est atteinte et le bot n’a pas pu terminer.",
             ja: "モデルの利用上限に達したため、ボットは最後まで完了できませんでした。", ko: "모델 사용 한도에 도달해 봇이 작업을 끝내지 못했습니다.",
             ptBR: "O limite de uso do modelo foi atingido e o bot não conseguiu terminar.",
             ru: "Достигнут лимит использования модели, и бот не смог закончить.", zh: "已达到模型用量上限，机器人未能完成。")
    }

    static func chatErrorSignIn(_ l: Locale) -> String {
        text(l, en: "The bot’s model account needs a new sign-in, so it could not finish.",
             de: "Das Modellkonto des Bots muss neu angemeldet werden, deshalb konnte er nicht fertig werden.",
             es: "La cuenta del modelo del bot necesita iniciar sesión de nuevo, por eso no pudo terminar.",
             fr: "Le compte du modèle du bot doit être reconnecté ; il n’a pas pu terminer.",
             ja: "ボットのモデルアカウントに再ログインが必要なため、最後まで完了できませんでした。",
             ko: "봇의 모델 계정에 다시 로그인해야 해서 작업을 끝내지 못했습니다.",
             ptBR: "A conta do modelo do bot precisa de um novo login, por isso ele não conseguiu terminar.",
             ru: "Нужно снова войти в аккаунт модели, поэтому бот не смог закончить.", zh: "机器人的模型账号需要重新登录，因此未能完成。")
    }

    static func chatPhotos(_ count: Int, _ l: Locale) -> String {
        count == 1
            ? text(l, en: "Photo", de: "Foto", es: "Foto", fr: "Photo", ja: "写真", ko: "사진", ptBR: "Foto", ru: "Фото", zh: "照片")
            : text(l, en: "\(count) photos", de: "\(count) Fotos", es: "\(count) fotos", fr: "\(count) photos", ja: "写真\(count)枚",
                   ko: "사진 \(count)장", ptBR: "\(count) fotos", ru: "Фото: \(count)", zh: "\(count) 张照片")
    }
}
