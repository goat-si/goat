import Foundation

extension GoatBotParityCopy {
    // MARK: Member editor (MobileBotProfileSheet.tsx)

    var editBot: String {
        BotL10n.text(locale, en: "Edit bot", de: "Bot bearbeiten", es: "Editar bot", fr: "Modifier le bot",
                     ja: "ボットを編集", ko: "봇 편집", ptBR: "Editar bot", ru: "Изменить бота", zh: "编辑机器人")
    }
    var editFootnote: String {
        BotL10n.text(locale,
                     en: "Changes reach the bot when it starts its next conversation session.",
                     de: "Änderungen gelten, sobald der Bot seine nächste Unterhaltungssitzung beginnt.",
                     es: "Los cambios se aplican cuando el bot inicie su próxima sesión de conversación.",
                     fr: "Les changements s’appliquent quand le bot démarre sa prochaine session de conversation.",
                     ja: "変更はボットが次の会話セッションを開始するときに反映されます。",
                     ko: "변경 사항은 봇이 다음 대화 세션을 시작할 때 적용됩니다.",
                     ptBR: "As alterações valem quando o bot iniciar a próxima sessão de conversa.",
                     ru: "Изменения вступят в силу, когда бот начнёт следующий сеанс разговора.",
                     zh: "更改将在机器人开始下一个对话会话时生效。")
    }
    var name: String {
        BotL10n.text(locale, en: "Name", de: "Name", es: "Nombre", fr: "Nom",
                     ja: "名前", ko: "이름", ptBR: "Nome", ru: "Имя", zh: "名称")
    }
    var purpose: String {
        BotL10n.text(locale, en: "Purpose", de: "Zweck", es: "Propósito", fr: "Rôle",
                     ja: "目的", ko: "목적", ptBR: "Finalidade", ru: "Назначение", zh: "用途")
    }
    var instructions: String {
        BotL10n.text(locale, en: "Instructions", de: "Anweisungen", es: "Instrucciones", fr: "Instructions",
                     ja: "指示", ko: "지침", ptBR: "Instruções", ru: "Инструкции", zh: "指令")
    }
    var avatar: String {
        BotL10n.text(locale, en: "Avatar", de: "Avatar", es: "Avatar", fr: "Avatar",
                     ja: "アバター", ko: "아바타", ptBR: "Avatar", ru: "Аватар", zh: "头像")
    }
    var face: String {
        BotL10n.text(locale, en: "Face", de: "Gesicht", es: "Cara", fr: "Visage",
                     ja: "顔", ko: "얼굴", ptBR: "Rosto", ru: "Лицо", zh: "脸部")
    }
    var color: String {
        BotL10n.text(locale, en: "Color", de: "Farbe", es: "Color", fr: "Couleur",
                     ja: "色", ko: "색상", ptBR: "Cor", ru: "Цвет", zh: "颜色")
    }
    var customColor: String {
        BotL10n.text(locale, en: "Current color", de: "Aktuelle Farbe", es: "Color actual", fr: "Couleur actuelle",
                     ja: "現在の色", ko: "현재 색상", ptBR: "Cor atual", ru: "Текущий цвет", zh: "当前颜色")
    }
    var choosePhoto: String {
        BotL10n.text(locale, en: "Choose photo", de: "Foto auswählen", es: "Elegir foto", fr: "Choisir une photo",
                     ja: "写真を選択", ko: "사진 선택", ptBR: "Escolher foto", ru: "Выбрать фото", zh: "选择照片")
    }
    var photoFailed: String {
        BotL10n.text(locale,
                     en: "Could not read the selected photo.",
                     de: "Das ausgewählte Foto konnte nicht gelesen werden.",
                     es: "No se pudo leer la foto seleccionada.",
                     fr: "Impossible de lire la photo sélectionnée.",
                     ja: "選択した写真を読み込めませんでした。",
                     ko: "선택한 사진을 읽지 못했습니다.",
                     ptBR: "Não foi possível ler a foto selecionada.",
                     ru: "Не удалось прочитать выбранное фото.",
                     zh: "无法读取所选照片。")
    }
    var useFace: String {
        BotL10n.text(locale, en: "Use animated face", de: "Animiertes Gesicht verwenden", es: "Usar cara animada",
                     fr: "Utiliser le visage animé", ja: "アニメーションの顔を使う", ko: "움직이는 얼굴 사용",
                     ptBR: "Usar rosto animado", ru: "Использовать анимированное лицо", zh: "使用动态脸部")
    }
    var crop: String {
        BotL10n.text(locale, en: "Image crop", de: "Bildzuschnitt", es: "Recorte de imagen", fr: "Recadrage de l’image",
                     ja: "画像の切り抜き", ko: "이미지 자르기", ptBR: "Recorte da imagem", ru: "Обрезка изображения",
                     zh: "图片裁剪")
    }
    var cropNames: [(id: String, label: String)] {
        [("circle", BotL10n.text(locale, en: "Circle", de: "Kreis", es: "Círculo", fr: "Cercle",
                                 ja: "円形", ko: "원형", ptBR: "Círculo", ru: "Круг", zh: "圆形")),
         ("rounded", BotL10n.text(locale, en: "Rounded", de: "Abgerundet", es: "Redondeado", fr: "Arrondi",
                                  ja: "角丸", ko: "둥근 사각형", ptBR: "Arredondado", ru: "Скруглённый", zh: "圆角")),
         ("square", BotL10n.text(locale, en: "Square", de: "Quadrat", es: "Cuadrado", fr: "Carré",
                                 ja: "四角形", ko: "사각형", ptBR: "Quadrado", ru: "Квадрат", zh: "方形"))]
    }
    var runtimeMode: String {
        BotL10n.text(locale, en: "Runtime mode", de: "Ausführungsmodus", es: "Modo de ejecución", fr: "Mode d’exécution",
                     ja: "実行モード", ko: "실행 모드", ptBR: "Modo de execução", ru: "Режим выполнения", zh: "运行模式")
    }
    var runtimeModes: [(id: String, label: String)] {
        [("approval-required", BotL10n.text(locale, en: "Supervised", de: "Mit Bestätigung", es: "Con supervisión",
                                            fr: "Avec supervision", ja: "承認制", ko: "감독", ptBR: "Supervisionado",
                                            ru: "С подтверждением", zh: "需审批")),
         ("auto-accept-edits", BotL10n.text(locale, en: "Auto-accept edits", de: "Bearbeitungen automatisch akzeptieren",
                                            es: "Aceptar cambios automáticamente",
                                            fr: "Accepter automatiquement les modifications", ja: "編集を自動承認",
                                            ko: "편집 자동 승인", ptBR: "Aceitar edições automaticamente",
                                            ru: "Автопринятие правок", zh: "自动接受编辑")),
         ("auto", auto),
         ("full-access", BotL10n.text(locale, en: "Full access", de: "Vollzugriff", es: "Acceso completo",
                                      fr: "Accès complet", ja: "フルアクセス", ko: "전체 접근", ptBR: "Acesso total",
                                      ru: "Полный доступ", zh: "完全访问"))]
    }
    var finalConfirm: String {
        BotL10n.text(locale,
                     en: "Final confirmation before external actions",
                     de: "Letzte Bestätigung vor externen Aktionen",
                     es: "Confirmación final antes de acciones externas",
                     fr: "Confirmation finale avant les actions externes",
                     ja: "外部操作の前に最終確認",
                     ko: "외부 작업 전 최종 확인",
                     ptBR: "Confirmação final antes de ações externas",
                     ru: "Финальное подтверждение перед внешними действиями",
                     zh: "执行外部操作前最终确认")
    }
    var finalConfirmDetail: String {
        BotL10n.text(locale,
                     en: "Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.",
                     de: "Standardmäßig aus: führt alles bis zum Ende aus. Ein: hält einmal an und fragt vor dem Senden, Posten, Kaufen, Löschen oder Einreichen.",
                     es: "Desactivada de forma predeterminada: completa todo de principio a fin. Activada: se detiene una vez para preguntar antes de enviar, publicar, comprar, eliminar o entregar.",
                     fr: "Désactivée par défaut : va jusqu’au bout sans s’arrêter. Activée : fait une pause pour demander avant d’envoyer, publier, acheter, supprimer ou soumettre.",
                     ja: "デフォルトはオフで、最後まで実行します。オンにすると、送信、投稿、購入、削除、提出の前に一度停止して確認します。",
                     ko: "기본값은 꺼짐이며 끝까지 진행합니다. 켜면 전송, 게시, 구매, 삭제, 제출 전에 한 번 멈추고 확인합니다.",
                     ptBR: "Desativada por padrão: conclui tudo do início ao fim. Ativada: pausa uma vez para perguntar antes de enviar, publicar, comprar, excluir ou submeter.",
                     ru: "По умолчанию выключено: задача выполняется до конца. Если включено, перед отправкой, публикацией, покупкой, удалением или подачей будет одна пауза для вопроса.",
                     zh: "默认关闭：一直执行到完成。开启后，在发送、发布、购买、删除或提交前会暂停一次并询问。")
    }
    var workMachine: String {
        BotL10n.text(locale, en: "Work machine", de: "Arbeitscomputer", es: "Equipo de trabajo", fr: "Ordinateur de travail",
                     ja: "作業用コンピューター", ko: "작업 컴퓨터", ptBR: "Computador de trabalho", ru: "Рабочий компьютер",
                     zh: "工作电脑")
    }
    var defaultMachine: String {
        BotL10n.text(locale, en: "App default", de: "App-Standard", es: "Predeterminado de la app",
                     fr: "Par défaut de l’app", ja: "アプリの既定", ko: "앱 기본값", ptBR: "Padrão do app",
                     ru: "По умолчанию в приложении", zh: "应用默认")
    }

    // MARK: Draft reply (MobileProactiveBriefingCard.tsx)

    var draftReply: String {
        BotL10n.text(locale, en: "Draft reply", de: "Antwortentwurf", es: "Borrador de respuesta",
                     fr: "Brouillon de réponse", ja: "返信の下書き", ko: "답장 초안", ptBR: "Rascunho de resposta",
                     ru: "Черновик ответа", zh: "回复草稿")
    }
    var draftNotice: String {
        BotL10n.text(locale,
                     en: "Never sent automatically. Review and edit before sending.",
                     de: "Wird nie automatisch gesendet. Vor dem Senden prüfen und bearbeiten.",
                     es: "Nunca se envía automáticamente. Revísalo y edítalo antes de enviarlo.",
                     fr: "Jamais envoyé automatiquement. Relisez et modifiez avant l’envoi.",
                     ja: "自動で送信されることはありません。送信前に確認して編集してください。",
                     ko: "자동으로 전송되지 않습니다. 보내기 전에 검토하고 수정하세요.",
                     ptBR: "Nunca é enviado automaticamente. Revise e edite antes de enviar.",
                     ru: "Никогда не отправляется автоматически. Проверьте и отредактируйте перед отправкой.",
                     zh: "绝不会自动发送。发送前请检查并编辑。")
    }
    var draftMessage: String {
        BotL10n.text(locale, en: "Draft reply message", de: "Text des Antwortentwurfs",
                     es: "Mensaje del borrador de respuesta", fr: "Message du brouillon de réponse",
                     ja: "返信の下書き本文", ko: "답장 초안 내용", ptBR: "Mensagem do rascunho de resposta",
                     ru: "Текст черновика ответа", zh: "回复草稿内容")
    }
    var preparingDraft: String {
        BotL10n.text(locale, en: "Preparing approval check...", de: "Genehmigungsprüfung wird vorbereitet...",
                     es: "Preparando la comprobación de aprobación...", fr: "Préparation de la vérification d’approbation...",
                     ja: "承認の確認を準備中...", ko: "승인 확인을 준비하는 중...", ptBR: "Preparando a verificação de aprovação...",
                     ru: "Подготовка проверки одобрения...", zh: "正在准备审批检查...")
    }
    var checkAgain: String {
        BotL10n.text(locale, en: "Check again", de: "Erneut prüfen", es: "Comprobar de nuevo", fr: "Vérifier à nouveau",
                     ja: "再確認", ko: "다시 확인", ptBR: "Verificar novamente", ru: "Проверить снова", zh: "重新检查")
    }
    var discard: String {
        BotL10n.text(locale, en: "Discard", de: "Verwerfen", es: "Descartar", fr: "Supprimer",
                     ja: "破棄", ko: "삭제", ptBR: "Descartar", ru: "Удалить", zh: "丢弃")
    }
    var sendReply: String {
        BotL10n.text(locale, en: "Send reply", de: "Antwort senden", es: "Enviar respuesta", fr: "Envoyer la réponse",
                     ja: "返信を送信", ko: "답장 보내기", ptBR: "Enviar resposta", ru: "Отправить ответ", zh: "发送回复")
    }
    var sendingReply: String {
        BotL10n.text(locale, en: "Sending...", de: "Wird gesendet...", es: "Enviando...", fr: "Envoi...",
                     ja: "送信中...", ko: "보내는 중...", ptBR: "Enviando...", ru: "Отправка...", zh: "正在发送...")
    }
    func channel(_ name: String, platform: String) -> String {
        let service = platform == "discord" ? "Discord" : "Slack"
        return BotL10n.text(locale, en: "\(service) channel: \(name)", de: "\(service)-Kanal: \(name)",
                            es: "Canal de \(service): \(name)", fr: "Canal \(service) : \(name)",
                            ja: "\(service) チャンネル: \(name)", ko: "\(service) 채널: \(name)",
                            ptBR: "Canal do \(service): \(name)", ru: "Канал \(service): \(name)",
                            zh: "\(service) 频道：\(name)")
    }
}
