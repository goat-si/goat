import Foundation

/// The words App Review asks for: consent before data goes to an AI provider, reports, and account deletion without a computer.
/// Every language is a parameter, so a missing translation does not compile. To move an entry into Localizable.xcstrings, use its
/// English as the key.
enum AppStoreComplianceL10n {
    // MARK: Sending to an AI provider (Guideline 5.1.2(i))

    static func consentTitle(_ provider: String?, _ l: Locale) -> String {
        guard let provider else {
            return BotL10n.text(
                l, en: "Send to the AI provider?", de: "An den KI-Anbieter senden?", es: "¿Enviar al proveedor de IA?",
                fr: "Envoyer au fournisseur d’IA ?", ja: "AIプロバイダーに送信しますか？", ko: "AI 제공업체에 보낼까요?",
                ptBR: "Enviar ao provedor de IA?", ru: "Отправить провайдеру ИИ?", zh: "发送给 AI 提供商？"
            )
        }
        return BotL10n.text(
            l, en: "Send to \(provider)?", de: "An \(provider) senden?", es: "¿Enviar a \(provider)?", fr: "Envoyer à \(provider) ?",
            ja: "\(provider)に送信しますか？", ko: "\(provider)에 보낼까요?", ptBR: "Enviar para \(provider)?",
            ru: "Отправить в \(provider)?", zh: "发送给 \(provider)？"
        )
    }

    static func consentBody(provider: String?, computer: String?, _ l: Locale) -> String {
        let computer = computer ?? BotL10n.text(
            l, en: "your computer", de: "deinem Computer", es: "tu ordenador", fr: "votre ordinateur", ja: "コンピュータ", ko: "컴퓨터",
            ptBR: "seu computador", ru: "вашем компьютере", zh: "你的电脑"
        )
        guard let provider else {
            return BotL10n.text(
                l,
                en: "Your messages, and the files and photos you attach, go to the AI provider set up on \(computer). It uses them to answer you.",
                de: "Deine Nachrichten sowie angehängte Dateien und Fotos gehen an den KI-Anbieter, der auf \(computer) eingerichtet ist. Er nutzt sie, um dir zu antworten.",
                es: "Tus mensajes y los archivos y fotos que adjuntes se envían al proveedor de IA configurado en \(computer), que los usa para responderte.",
                fr: "Vos messages, ainsi que les fichiers et photos joints, sont envoyés au fournisseur d’IA configuré sur \(computer), qui les utilise pour vous répondre.",
                ja: "メッセージと、添付したファイルや写真は、\(computer)に設定されているAIプロバイダーに送信され、回答に使われます。",
                ko: "보내는 메시지와 첨부한 파일, 사진은 \(computer)에 설정된 AI 제공업체에 전달되어 답변을 만드는 데 쓰입니다.",
                ptBR: "Suas mensagens e os arquivos e fotos anexados vão para o provedor de IA configurado em \(computer), que os usa para responder a você.",
                ru: "Ваши сообщения, а также прикреплённые файлы и фото отправляются провайдеру ИИ, настроенному на \(computer). Он использует их для ответа.",
                zh: "你的消息以及附加的文件和照片会发送给 \(computer) 上设置的 AI 提供商，用于回答你。"
            )
        }
        return BotL10n.text(
            l,
            en: "Your messages, and the files and photos you attach, go to \(provider), the AI provider set up on \(computer). It uses them to answer you.",
            de: "Deine Nachrichten sowie angehängte Dateien und Fotos gehen an \(provider), den auf \(computer) eingerichteten KI-Anbieter. Er nutzt sie, um dir zu antworten.",
            es: "Tus mensajes y los archivos y fotos que adjuntes se envían a \(provider), el proveedor de IA configurado en \(computer), que los usa para responderte.",
            fr: "Vos messages, ainsi que les fichiers et photos joints, sont envoyés à \(provider), le fournisseur d’IA configuré sur \(computer), qui les utilise pour vous répondre.",
            ja: "メッセージと、添付したファイルや写真は、\(computer)に設定されているAIプロバイダーの\(provider)に送信され、回答に使われます。",
            ko: "보내는 메시지와 첨부한 파일, 사진은 \(computer)에 설정된 AI 제공업체 \(provider)에 전달되어 답변을 만드는 데 쓰입니다.",
            ptBR: "Suas mensagens e os arquivos e fotos anexados vão para \(provider), o provedor de IA configurado em \(computer), que os usa para responder a você.",
            ru: "Ваши сообщения, а также прикреплённые файлы и фото отправляются в \(provider), провайдеру ИИ, настроенному на \(computer). Он использует их для ответа.",
            zh: "你的消息以及附加的文件和照片会发送给 \(computer) 上设置的 AI 提供商 \(provider)，用于回答你。"
        )
    }

    static func consentOnce(_ l: Locale) -> String {
        BotL10n.text(
            l,
            en: "GOAT asks once for each provider on a computer. You can take this back in Settings, under About.",
            de: "GOAT fragt pro Anbieter und Computer einmal. Du kannst das in den Einstellungen unter „Info“ widerrufen.",
            es: "GOAT pregunta una vez por cada proveedor de un ordenador. Puedes retirarlo en Ajustes, en Acerca de.",
            fr: "GOAT demande une fois par fournisseur et par ordinateur. Vous pouvez revenir sur ce choix dans Réglages, sous À propos.",
            ja: "確認はコンピュータのプロバイダーごとに1回です。設定の「情報」でいつでも取り消せます。",
            ko: "컴퓨터의 제공업체마다 한 번만 묻습니다. 설정의 정보에서 언제든 철회할 수 있습니다.",
            ptBR: "O GOAT pergunta uma vez para cada provedor de um computador. Você pode retirar isso em Ajustes, em Sobre.",
            ru: "GOAT спрашивает один раз для каждого провайдера на компьютере. Отозвать согласие можно в настройках, в разделе «О приложении».",
            zh: "每台电脑的每个提供商只询问一次。你可以在设置的“关于”中撤回。"
        )
    }

    static func agree(_ l: Locale) -> String {
        BotL10n.text(l, en: "Agree", de: "Zustimmen", es: "Aceptar", fr: "Accepter", ja: "同意する", ko: "동의",
                     ptBR: "Concordar", ru: "Согласиться", zh: "同意")
    }

    static func notNow(_ l: Locale) -> String {
        BotL10n.text(l, en: "Not now", de: "Nicht jetzt", es: "Ahora no", fr: "Pas maintenant", ja: "今はしない", ko: "나중에",
                     ptBR: "Agora não", ru: "Не сейчас", zh: "暂不")
    }

    static func privacyPolicy(_ l: Locale) -> String {
        BotL10n.text(l, en: "Privacy Policy", de: "Datenschutzerklärung", es: "Política de privacidad", fr: "Politique de confidentialité",
                     ja: "プライバシーポリシー", ko: "개인정보 처리방침", ptBR: "Política de Privacidade",
                     ru: "Политика конфиденциальности", zh: "隐私政策")
    }

    static func withdrawConsent(_ l: Locale) -> String {
        BotL10n.text(l, en: "Stop sharing with AI providers", de: "Nicht mehr mit KI-Anbietern teilen",
                     es: "Dejar de compartir con proveedores de IA", fr: "Ne plus partager avec les fournisseurs d’IA",
                     ja: "AIプロバイダーへの共有をやめる", ko: "AI 제공업체 전달 동의 철회",
                     ptBR: "Parar de compartilhar com provedores de IA", ru: "Не передавать данные провайдерам ИИ", zh: "停止与 AI 提供商共享")
    }

    static func withdrawConsentDetail(_ l: Locale) -> String {
        BotL10n.text(l, en: "GOAT asks again before your next message.", de: "GOAT fragt vor deiner nächsten Nachricht erneut.",
                     es: "GOAT volverá a preguntar antes de tu próximo mensaje.", fr: "GOAT redemandera avant votre prochain message.",
                     ja: "次のメッセージの前にもう一度確認します。", ko: "다음 메시지를 보내기 전에 다시 묻습니다.",
                     ptBR: "O GOAT perguntará de novo antes da próxima mensagem.", ru: "GOAT спросит снова перед следующим сообщением.",
                     zh: "发送下一条消息前会再次询问。")
    }

    static func uploadNeedsConsent(_ l: Locale) -> String {
        BotL10n.text(l, en: "Not uploaded. Tap to choose again.", de: "Nicht hochgeladen. Tippe, um neu zu wählen.",
                     es: "No se ha subido. Toca para elegir de nuevo.", fr: "Non envoyé. Touchez pour choisir à nouveau.",
                     ja: "アップロードされていません。タップして選び直してください。", ko: "업로드하지 않았습니다. 탭해서 다시 선택하세요.",
                     ptBR: "Não enviado. Toque para escolher de novo.", ru: "Не загружено. Нажмите, чтобы выбрать снова.", zh: "未上传。轻点重新选择。")
    }

    static func replyNeedsConsent(_ l: Locale) -> String {
        BotL10n.text(
            l,
            en: "Your reply was not sent or kept. Open the thread to agree to the AI provider first.",
            de: "Deine Antwort wurde weder gesendet noch gespeichert. Öffne den Thread und stimme zuerst dem KI-Anbieter zu.",
            es: "Tu respuesta no se ha enviado ni guardado. Abre el hilo y acepta primero el proveedor de IA.",
            fr: "Votre réponse n’a été ni envoyée ni conservée. Ouvrez le fil et acceptez d’abord le fournisseur d’IA.",
            ja: "返信は送信も保存もされていません。スレッドを開き、先にAIプロバイダーへの送信に同意してください。",
            ko: "답장을 보내지 않았고 저장하지도 않았습니다. 스레드를 열어 AI 제공업체 전달에 먼저 동의하세요.",
            ptBR: "Sua resposta não foi enviada nem salva. Abra a conversa e aceite primeiro o provedor de IA.",
            ru: "Ответ не отправлен и не сохранён. Откройте тред и сначала согласитесь на передачу провайдеру ИИ.",
            zh: "你的回复未发送也未保存。请先打开线程并同意发送给 AI 提供商。"
        )
    }

    // MARK: Live voice (Guideline 5.1.2(i))

    static func voiceNotice(provider: String, isBot: Bool, _ l: Locale) -> String {
        if isBot {
            return BotL10n.text(
                l,
                en: "Your speech and the recent messages of this chat go to \(provider). What you say may be sent directly to this chat.",
                de: "Deine Sprache und die letzten Nachrichten dieses Chats gehen an \(provider). Was du sagst, kann direkt in diesen Chat gesendet werden.",
                es: "Tu voz y los mensajes recientes de este chat se envían a \(provider). Lo que digas puede enviarse directamente a este chat.",
                fr: "Votre voix et les messages récents de ce chat sont envoyés à \(provider). Vos paroles peuvent être envoyées directement dans ce chat.",
                ja: "音声とこのチャットの最近のメッセージは\(provider)に送信されます。話した内容はこのチャットに直接送信されることがあります。",
                ko: "음성과 이 채팅의 최근 메시지가 \(provider)에 전달돼요. 말한 내용이 이 채팅으로 바로 전송될 수 있어요.",
                ptBR: "Sua voz e as mensagens recentes deste chat vão para \(provider). O que você disser pode ser enviado direto para este chat.",
                ru: "Ваша речь и последние сообщения этого чата отправляются в \(provider). Сказанное может сразу попасть в этот чат.",
                zh: "你的语音和此聊天的近期消息会发送给 \(provider)。你说的话可能会直接发送到此聊天。"
            )
        }
        return BotL10n.text(
            l,
            en: "On this computer, voice follows the thread you open. Your speech and recent messages go to \(provider). What you say can be sent as chat messages.",
            de: "Auf diesem Computer folgt die Sprache dem geöffneten Thread. Deine Sprache und die letzten Nachrichten gehen an \(provider). Was du sagst, kann als Chatnachricht gesendet werden.",
            es: "En este ordenador, la voz sigue el hilo que abras. Tu voz y los mensajes recientes se envían a \(provider). Lo que digas puede enviarse como mensajes.",
            fr: "Sur cet ordinateur, la voix suit le fil que vous ouvrez. Votre voix et les messages récents sont envoyés à \(provider). Vos paroles peuvent être envoyées sous forme de messages.",
            ja: "このコンピュータでは、開いているスレッドで音声が続きます。音声と最近のメッセージは\(provider)に送信されます。話した内容はチャットメッセージとして送信されることがあります。",
            ko: "이 컴퓨터에서는 음성이 여는 스레드를 따라가요. 음성과 최근 메시지가 \(provider)에 전달되고, 말한 내용이 채팅 메시지로 전송될 수 있어요.",
            ptBR: "Neste computador, a voz acompanha a conversa que você abrir. Sua voz e as mensagens recentes vão para \(provider). O que você disser pode ser enviado como mensagens.",
            ru: "На этом компьютере голос следует за открытым тредом. Ваша речь и последние сообщения отправляются в \(provider). Сказанное может отправляться как сообщения чата.",
            zh: "在这台电脑上，语音会跟随你打开的线程。你的语音和近期消息会发送给 \(provider)。你说的话可能会作为聊天消息发送。"
        )
    }

    static func voiceNoticeOnComputer(_ l: Locale) -> String {
        BotL10n.text(
            l,
            en: "A speech model on this computer turns your speech into text. The text is sent to the chat as messages, and the chat’s AI provider answers them.",
            de: "Ein Sprachmodell auf diesem Computer wandelt deine Sprache in Text um. Der Text wird als Nachricht in den Chat gesendet und vom KI-Anbieter des Chats beantwortet.",
            es: "Un modelo de voz en este ordenador convierte tu voz en texto. El texto se envía al chat como mensajes y responde el proveedor de IA del chat.",
            fr: "Un modèle vocal sur cet ordinateur transforme votre voix en texte. Le texte est envoyé dans le chat sous forme de messages, auxquels répond le fournisseur d’IA du chat.",
            ja: "このコンピュータの音声モデルが音声を文字に変換します。文字はメッセージとしてチャットに送信され、チャットのAIプロバイダーが回答します。",
            ko: "이 컴퓨터의 음성 모델이 말을 글로 바꿔요. 바뀐 글은 채팅에 메시지로 전송되고, 채팅의 AI 제공업체가 답해요.",
            ptBR: "Um modelo de fala neste computador transforma sua voz em texto. O texto é enviado ao chat como mensagens, e o provedor de IA do chat responde.",
            ru: "Речевая модель на этом компьютере превращает речь в текст. Текст отправляется в чат как сообщения, и отвечает на них провайдер ИИ этого чата.",
            zh: "这台电脑上的语音模型会把你的语音转成文字。文字会作为消息发送到聊天，由该聊天的 AI 提供商回答。"
        )
    }

    // MARK: Reporting (Guideline 1.2)

    static func report(_ l: Locale) -> String {
        BotL10n.text(l, en: "Report a problem", de: "Problem melden", es: "Informar de un problema", fr: "Signaler un problème",
                     ja: "問題を報告", ko: "문제 신고", ptBR: "Relatar um problema", ru: "Сообщить о проблеме", zh: "报告问题")
    }

    static func reportPrompt(_ l: Locale) -> String {
        BotL10n.text(l, en: "What is wrong?", de: "Was stimmt nicht?", es: "¿Qué ocurre?", fr: "Quel est le problème ?",
                     ja: "どのような問題ですか？", ko: "어떤 문제가 있나요?", ptBR: "O que há de errado?", ru: "Что не так?", zh: "出了什么问题？")
    }

    static func reportFailedTitle(_ l: Locale) -> String {
        BotL10n.text(l, en: "No mail app is set up", de: "Keine Mail-App eingerichtet", es: "No hay ninguna app de correo configurada",
                     fr: "Aucune app de messagerie configurée", ja: "メールアプリが設定されていません", ko: "설정된 메일 앱이 없습니다",
                     ptBR: "Nenhum app de e-mail configurado", ru: "Почтовое приложение не настроено", zh: "未设置邮件应用")
    }

    static func reportFailedBody(_ address: String, _ l: Locale) -> String {
        BotL10n.text(l, en: "Copy the report and send it to \(address).", de: "Kopiere die Meldung und sende sie an \(address).",
                     es: "Copia el informe y envíalo a \(address).", fr: "Copiez le signalement et envoyez-le à \(address).",
                     ja: "報告をコピーして\(address)に送信してください。", ko: "신고 내용을 복사해 \(address) 주소로 보내 주세요.",
                     ptBR: "Copie o relato e envie para \(address).", ru: "Скопируйте сообщение и отправьте его на \(address).",
                     zh: "请复制报告并发送至 \(address)。")
    }

    static func copyReport(_ l: Locale) -> String {
        BotL10n.text(l, en: "Copy report", de: "Meldung kopieren", es: "Copiar informe", fr: "Copier le signalement", ja: "報告をコピー",
                     ko: "신고 내용 복사", ptBR: "Copiar relato", ru: "Скопировать", zh: "复制报告")
    }

    // MARK: Account (Guidelines 3.1.1 and 5.1.1(v))

    static func relay(_ l: Locale) -> String {
        BotL10n.text(l, en: "Relay", de: "Relay", es: "Relay", fr: "Relais", ja: "リレー", ko: "릴레이", ptBR: "Relay", ru: "Ретранслятор", zh: "中继")
    }

    static func plan(_ l: Locale) -> String {
        BotL10n.text(l, en: "Plan", de: "Tarif", es: "Plan", fr: "Forfait", ja: "プラン", ko: "플랜", ptBR: "Plano", ru: "План", zh: "方案")
    }

    static func unpairedAccount(_ l: Locale) -> String {
        BotL10n.text(l, en: "Pair a computer to see its account and mesh binding here.",
                     de: "Kopple einen Computer, um sein Konto und seine Mesh-Bindung hier zu sehen.",
                     es: "Vincula un ordenador para ver aquí su cuenta y su enlace de malla.",
                     fr: "Associez un ordinateur pour voir ici son compte et sa liaison au maillage.",
                     ja: "コンピュータをペアリングすると、アカウントとメッシュの連携がここに表示されます。",
                     ko: "컴퓨터를 연결하면 그 컴퓨터의 계정과 메시 연결 상태가 여기에 표시됩니다.",
                     ptBR: "Pareie um computador para ver aqui a conta e o vínculo de malha dele.",
                     ru: "Подключите компьютер, чтобы видеть здесь его аккаунт и привязку к сети.",
                     zh: "配对电脑后，可在此查看其账户和网格绑定。")
    }

    static func deleteOnWeb(_ l: Locale) -> String {
        BotL10n.text(l, en: "Opens trygoat.ai to delete the GOAT account you signed in with. No computer is needed.",
                     de: "Öffnet trygoat.ai, um das GOAT-Konto zu löschen, mit dem du angemeldet bist. Kein Computer nötig.",
                     es: "Abre trygoat.ai para eliminar la cuenta de GOAT con la que iniciaste sesión. No hace falta un ordenador.",
                     fr: "Ouvre trygoat.ai pour supprimer le compte GOAT avec lequel vous vous êtes connecté. Aucun ordinateur requis.",
                     ja: "trygoat.aiを開き、サインインしたGOATアカウントを削除します。コンピュータは不要です。",
                     ko: "trygoat.ai를 열어 로그인한 GOAT 계정을 삭제합니다. 컴퓨터가 없어도 됩니다.",
                     ptBR: "Abre trygoat.ai para excluir a conta GOAT com que você entrou. Não é preciso um computador.",
                     ru: "Открывает trygoat.ai, чтобы удалить аккаунт GOAT, с которым вы вошли. Компьютер не нужен.",
                     zh: "打开 trygoat.ai 删除你登录的 GOAT 账户，无需电脑。")
    }

    static func couldNotOpen(_ address: String, _ l: Locale) -> String {
        BotL10n.text(l, en: "Could not open the page. Visit \(address)", de: "Die Seite konnte nicht geöffnet werden. Besuche \(address)",
                     es: "No se pudo abrir la página. Visita \(address)", fr: "Impossible d’ouvrir la page. Consultez \(address)",
                     ja: "ページを開けませんでした。次のアドレスにアクセスしてください: \(address)", ko: "페이지를 열지 못했습니다. 다음 주소로 접속하세요: \(address)",
                     ptBR: "Não foi possível abrir a página. Acesse \(address)", ru: "Не удалось открыть страницу. Перейдите на \(address)",
                     zh: "无法打开页面。请访问 \(address)")
    }

    // MARK: Settings, Threads (Guideline 2.2)

    static func threadList(_ l: Locale) -> String {
        BotL10n.text(l, en: "Thread list", de: "Threadliste", es: "Lista de hilos", fr: "Liste des fils", ja: "スレッド一覧", ko: "스레드 목록",
                     ptBR: "Lista de conversas", ru: "Список тредов", zh: "线程列表")
    }

    static func toolCallsInChat(_ l: Locale) -> String {
        BotL10n.text(l, en: "Tool calls in chat", de: "Werkzeugaufrufe im Chat", es: "Llamadas a herramientas en el chat",
                     fr: "Appels d’outils dans le chat", ja: "チャット内のツール呼び出し", ko: "채팅 속 도구 호출",
                     ptBR: "Chamadas de ferramentas no chat", ru: "Вызовы инструментов в чате", zh: "聊天中的工具调用")
    }
}
