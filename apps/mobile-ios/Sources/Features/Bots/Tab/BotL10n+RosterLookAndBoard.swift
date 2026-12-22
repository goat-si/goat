import Foundation

/// Copy of the roster search, the unread marker, the New bot look, fast replies and the Board handoff. Where the React
/// Native or web app has the words, these are its translations.
extension BotL10n {
    static func searchBots(_ l: Locale) -> String {
        text(l, en: "Search bots", de: "Bots suchen", es: "Buscar bots",
             fr: "Rechercher des bots", ja: "ボットを検索", ko: "봇 검색",
             ptBR: "Pesquisar bots", ru: "Поиск ботов", zh: "搜索机器人")
    }

    static func noResults(_ l: Locale) -> String {
        text(l, en: "No results", de: "Keine Ergebnisse", es: "Sin resultados",
             fr: "Aucun résultat", ja: "結果なし", ko: "결과 없음",
             ptBR: "Nenhum resultado", ru: "Ничего не найдено", zh: "无结果")
    }

    static func unread(_ l: Locale) -> String {
        text(l, en: "Unread", de: "Ungelesen", es: "No leído",
             fr: "Non lu", ja: "未読", ko: "읽지 않음",
             ptBR: "Não lido", ru: "Не прочитано", zh: "未读")
    }

    static func messageStillInBox(_ l: Locale) -> String {
        text(l, en: "Your message is still in the box", de: "Deine Nachricht steht noch im Eingabefeld", es: "Tu mensaje sigue en el cuadro de texto",
             fr: "Votre message est toujours dans la zone de saisie", ja: "入力中のメッセージが残っています", ko: "작성 중인 메시지가 남아 있어요",
             ptBR: "Sua mensagem ainda está na caixa de texto", ru: "Ваше сообщение ещё в поле ввода", zh: "输入框中还有未发送的消息")
    }

    static func sendOrClearFirst(_ l: Locale) -> String {
        text(l, en: "Send or clear it, then try again to start this request.", de: "Sende oder lösche sie und versuche es dann erneut.", es: "Envíalo o bórralo y vuelve a intentarlo.",
             fr: "Envoyez-le ou effacez-le, puis réessayez.", ja: "送信または消去してから、もう一度お試しください。", ko: "보내거나 지운 다음 다시 시도하세요.",
             ptBR: "Envie ou apague a mensagem e tente novamente.", ru: "Отправьте или удалите его и повторите попытку.", zh: "请先发送或清空，然后重试。")
    }

    static func model(_ l: Locale) -> String {
        text(l, en: "Model", de: "Modell", es: "Modelo",
             fr: "Modèle", ja: "モデル", ko: "모델",
             ptBR: "Modelo", ru: "Модель", zh: "模型")
    }

    static func color(_ l: Locale) -> String {
        text(l, en: "Color", de: "Farbe", es: "Color",
             fr: "Couleur", ja: "色", ko: "색상",
             ptBR: "Cor", ru: "Цвет", zh: "颜色")
    }

    static func automatic(_ l: Locale) -> String {
        text(l, en: "Automatic", de: "Automatisch", es: "Automático",
             fr: "Automatique", ja: "自動", ko: "자동",
             ptBR: "Automático", ru: "Автоматически", zh: "自动")
    }

    static func generateWithAI(_ l: Locale) -> String {
        text(l, en: "Generate with AI", de: "Mit KI generieren", es: "Generar con IA",
             fr: "Générer avec l’IA", ja: "AI で生成", ko: "AI로 생성",
             ptBR: "Gerar com IA", ru: "Создать с ИИ", zh: "AI 生成")
    }

    static func generate(_ l: Locale) -> String {
        text(l, en: "Generate", de: "Generieren", es: "Generar",
             fr: "Générer", ja: "生成", ko: "생성",
             ptBR: "Gerar", ru: "Сгенерировать", zh: "生成")
    }

    static func regenerate(_ l: Locale) -> String {
        text(l, en: "Regenerate", de: "Neu generieren", es: "Regenerar",
             fr: "Régénérer", ja: "再生成", ko: "다시 생성",
             ptBR: "Gerar novamente", ru: "Сгенерировать снова", zh: "重新生成")
    }

    static func generating(_ l: Locale) -> String {
        text(l, en: "Generating…", de: "Wird generiert…", es: "Generando…",
             fr: "Génération…", ja: "生成中…", ko: "생성 중…",
             ptBR: "Gerando…", ru: "Генерация…", zh: "正在生成…")
    }

    static func useThisImage(_ l: Locale) -> String {
        text(l, en: "Use this image", de: "Dieses Bild verwenden", es: "Usar esta imagen",
             fr: "Utiliser cette image", ja: "この画像を使う", ko: "이 이미지 사용",
             ptBR: "Usar esta imagem", ru: "Использовать это изображение", zh: "使用此图像")
    }

    static func style(_ l: Locale) -> String {
        text(l, en: "Style", de: "Stil", es: "Estilo",
             fr: "Style", ja: "スタイル", ko: "스타일",
             ptBR: "Estilo", ru: "Стиль", zh: "风格")
    }

    static func imageModel(_ l: Locale) -> String {
        text(l, en: "Image model", de: "Bildmodell", es: "Modelo de imagen",
             fr: "Modèle d’image", ja: "画像モデル", ko: "이미지 모델",
             ptBR: "Modelo de imagem", ru: "Модель изображений", zh: "图像模型")
    }

    static func describeBotFace(_ l: Locale) -> String {
        text(l, en: "Describe the bot face", de: "Bot-Gesicht beschreiben", es: "Describe la cara del bot",
             fr: "Décrivez le visage du bot", ja: "ボットの顔を説明", ko: "봇 얼굴 설명",
             ptBR: "Descreva o rosto do bot", ru: "Опишите лицо бота", zh: "描述机器人头像")
    }

    static func imageGeneratorNeeded(_ l: Locale) -> String {
        text(l, en: "Configure an image generator (local CLI or API key) in Settings → Providers to generate bot avatars.", de: "Richte einen Bildgenerator (lokale CLI oder API-Key) unter Einstellungen → Anbieter ein, um Avatare zu generieren.", es: "Configura un generador de imágenes (CLI local o clave API) en Ajustes → Proveedores para generar avatares.",
             fr: "Configurez un générateur d’image (CLI locale ou clé API) dans Paramètres → Fournisseurs pour générer des avatars.", ja: "ボットアバターを生成するには、設定 → プロバイダーで画像生成（ローカル CLI または API キー）を設定してください。", ko: "봇 아바타를 생성하려면 설정 → 프로바이더에서 이미지 생성기(로컬 CLI 또는 API 키)를 설정하세요.",
             ptBR: "Configure um gerador de imagens (CLI local ou chave de API) em Configurações → Provedores para gerar avatares.", ru: "Настройте генератор изображений (локальный CLI или API-ключ) в Настройки → Провайдеры, чтобы создавать аватары.", zh: "请在设置 → 提供商中配置图像生成器（本地 CLI 或 API 密钥）以生成机器人头像。")
    }

    static func picksStayBehind(_ l: Locale) -> String {
        text(l, en: "This bot now starts on another computer, so the chosen model and picture were cleared. You can choose them again.",
             de: "Dieser Bot startet jetzt auf einem anderen Computer, daher wurden Modell und Bild zurückgesetzt. Du kannst sie erneut wählen.",
             es: "Este bot ahora se inicia en otro equipo, así que se quitaron el modelo y la imagen elegidos. Puedes elegirlos de nuevo.",
             fr: "Ce bot démarre désormais sur un autre ordinateur ; le modèle et l’image choisis ont été effacés. Vous pouvez les choisir à nouveau.",
             ja: "このボットは別のコンピューターで開始されるようになったため、選択したモデルと画像を取り消しました。もう一度選べます。",
             ko: "이 봇은 이제 다른 컴퓨터에서 시작돼서 선택한 모델과 사진을 지웠어요. 다시 선택할 수 있어요.",
             ptBR: "Este bot agora começa em outro computador, então o modelo e a imagem escolhidos foram removidos. Você pode escolhê-los de novo.",
             ru: "Теперь этот бот запускается на другом компьютере, поэтому выбранные модель и изображение сброшены. Их можно выбрать снова.",
             zh: "此机器人现在会在另一台电脑上启动，因此已清除所选的模型和图片。你可以重新选择。")
    }

    static func fastReplies(_ l: Locale) -> String {
        text(l, en: "Fast replies", de: "Schnelle Antworten", es: "Respuestas rápidas",
             fr: "Réponses rapides", ja: "高速応答", ko: "빠른 답변",
             ptBR: "Respostas rápidas", ru: "Быстрые ответы", zh: "快速回复")
    }

    static func fastRepliesDetail(_ l: Locale) -> String {
        text(l, en: "Quick messages can use a faster model from the same provider account.", de: "Kurze Nachrichten können ein schnelleres Modell desselben Anbieterkontos verwenden.", es: "Los mensajes breves pueden usar un modelo más rápido de la misma cuenta de proveedor.",
             fr: "Les messages courts peuvent utiliser un modèle plus rapide du même compte fournisseur.", ja: "短いメッセージに同じプロバイダーアカウントの高速モデルを使用できます。", ko: "짧은 메시지에 같은 프로바이더 계정의 빠른 모델을 사용할 수 있어요.",
             ptBR: "Mensagens curtas podem usar um modelo mais rápido da mesma conta de provedor.", ru: "Для коротких сообщений можно использовать более быструю модель того же аккаунта провайдера.", zh: "简短消息可以使用同一提供商账户中更快的模型。")
    }

    static func board(_ l: Locale) -> String {
        text(l, en: "Board", de: "Board", es: "Tablero",
             fr: "Tableau", ja: "ボード", ko: "보드",
             ptBR: "Quadro", ru: "Доска", zh: "看板")
    }

    static func joinBoard(_ l: Locale) -> String {
        text(l, en: "Join board", de: "Board beitreten", es: "Unirse al tablero",
             fr: "Rejoindre le tableau", ja: "ボードに参加", ko: "보드에 참여",
             ptBR: "Participar do quadro", ru: "Присоединиться к доске", zh: "加入看板")
    }

    static func handoffDetails(_ l: Locale) -> String {
        text(l, en: "Handoff details", de: "Übergabedetails", es: "Detalles del traspaso",
             fr: "Détails du transfert", ja: "引き継ぎの詳細", ko: "인계 내용",
             ptBR: "Detalhes da transferência", ru: "Подробности передачи", zh: "交接详情")
    }

    static func goal(_ l: Locale) -> String {
        text(l, en: "Goal", de: "Ziel", es: "Objetivo",
             fr: "Objectif", ja: "目標", ko: "목표",
             ptBR: "Objetivo", ru: "Цель", zh: "目标")
    }

    static func outcomes(_ l: Locale) -> String {
        text(l, en: "Outcomes", de: "Ergebnisse", es: "Resultados",
             fr: "Résultats", ja: "成果", ko: "결과",
             ptBR: "Resultados", ru: "Результаты", zh: "成果")
    }

    static func members(_ l: Locale) -> String {
        text(l, en: "Members", de: "Mitglieder", es: "Miembros",
             fr: "Membres", ja: "メンバー", ko: "멤버",
             ptBR: "Membros", ru: "Участники", zh: "成员")
    }

    static func boardReadOnly(_ l: Locale) -> String {
        text(l, en: "This board is read-only.", de: "Dieses Board ist schreibgeschützt.", es: "Este tablero es de solo lectura.",
             fr: "Ce tableau est en lecture seule.", ja: "このボードは読み取り専用です。", ko: "이 보드는 읽기 전용이에요.",
             ptBR: "Este quadro é somente leitura.", ru: "Эта доска доступна только для чтения.", zh: "此看板为只读。")
    }

    static func noBoardYet(_ l: Locale) -> String {
        text(l, en: "This bot has no board yet.", de: "Dieser Bot hat noch kein Board.", es: "Este bot aún no tiene tablero.",
             fr: "Ce bot n’a pas encore de tableau.", ja: "このボットにはまだボードがありません。", ko: "이 봇에는 아직 보드가 없어요.",
             ptBR: "Este bot ainda não tem um quadro.", ru: "У этого бота ещё нет доски.", zh: "此机器人还没有看板。")
    }

    static func joinBoardFor(_ title: String, _ l: Locale) -> String {
        text(l, en: "Join the board for \(title)?", de: "Dem Board für \(title) beitreten?", es: "¿Unirse al tablero de \(title)?",
             fr: "Rejoindre le tableau de \(title) ?", ja: "\(title) のボードに参加しますか？", ko: "\(title)의 보드에 참여할까요?",
             ptBR: "Participar do quadro de \(title)?", ru: "Присоединиться к доске \(title)?", zh: "加入 \(title) 的看板？")
    }

    static func callNeedsOtherProvider(_ l: Locale) -> String {
        text(l, en: "Live voice on this computer runs through ChatGPT or an OpenAI key, and this app can't make calls that way yet. To call from here, add a Gemini or Grok key, or turn on local speech on the computer.",
             de: "Die Live-Sprache auf diesem Computer läuft über ChatGPT oder einen OpenAI-Schlüssel, und so kann diese App noch nicht anrufen. Füge einen Gemini- oder Grok-Schlüssel hinzu oder aktiviere die lokale Sprache auf dem Computer.",
             es: "La voz en vivo de este equipo funciona con ChatGPT o una clave de OpenAI, y esta app aún no puede llamar así. Para llamar desde aquí, añade una clave de Gemini o Grok, o activa la voz local en el equipo.",
             fr: "La voix en direct de cet ordinateur passe par ChatGPT ou une clé OpenAI, et cette app ne peut pas encore appeler ainsi. Pour appeler d’ici, ajoutez une clé Gemini ou Grok, ou activez la voix locale sur l’ordinateur.",
             ja: "このコンピューターのライブ音声は ChatGPT または OpenAI キーを使いますが、このアプリはまだその方法で通話できません。ここから通話するには、Gemini か Grok のキーを追加するか、コンピューターでローカル音声をオンにしてください。",
             ko: "이 컴퓨터의 라이브 음성은 ChatGPT 로그인이나 OpenAI 키로 연결되는데, 이 앱은 아직 그 방식으로 통화할 수 없어요. 여기서 통화하려면 Gemini나 Grok 키를 추가하거나 컴퓨터에서 로컬 음성을 켜세요.",
             ptBR: "A voz ao vivo deste computador usa o ChatGPT ou uma chave da OpenAI, e este app ainda não faz chamadas assim. Para ligar daqui, adicione uma chave do Gemini ou do Grok ou ative a voz local no computador.",
             ru: "Голосовая связь на этом компьютере работает через ChatGPT или ключ OpenAI, а это приложение пока не умеет так звонить. Чтобы звонить отсюда, добавьте ключ Gemini или Grok либо включите локальную речь на компьютере.",
             zh: "此电脑的实时语音通过 ChatGPT 或 OpenAI 密钥连接，而本应用暂时无法以这种方式通话。要从这里通话，请添加 Gemini 或 Grok 密钥，或在电脑上开启本地语音。")
    }

    static func cannotCallYet(_ l: Locale) -> String {
        text(l, en: "Can't call from here yet",
             de: "Anrufe von hier sind noch nicht möglich",
             es: "Aún no se puede llamar desde aquí",
             fr: "Appel impossible d’ici pour l’instant",
             ja: "ここからはまだ通話できません",
             ko: "여기서는 아직 통화할 수 없어요",
             ptBR: "Ainda não é possível ligar daqui",
             ru: "Отсюда пока нельзя позвонить",
             zh: "暂时无法从这里通话")
    }
}
