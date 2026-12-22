import Foundation

/// Approval card copy.
extension BotL10n {
    static func chatApprovalRunCommand(_ l: Locale) -> String {
        text(
            l, en: "Run a command", de: "Befehl ausführen", es: "Ejecutar un comando", fr: "Exécuter une commande",
            ja: "コマンドを実行", ko: "명령 실행", ptBR: "Executar um comando", ru: "Выполнить команду", zh: "运行命令"
        )
    }

    static func chatApprovalReadFile(_ l: Locale) -> String {
        text(
            l, en: "Read a file", de: "Datei lesen", es: "Leer un archivo", fr: "Lire un fichier", ja: "ファイルを読み取る",
            ko: "파일 읽기", ptBR: "Ler um arquivo", ru: "Прочитать файл", zh: "读取文件"
        )
    }

    static func chatApprovalChangeFiles(_ l: Locale) -> String {
        text(
            l, en: "Change files", de: "Dateien ändern", es: "Modificar archivos", fr: "Modifier des fichiers",
            ja: "ファイルを変更", ko: "파일 변경", ptBR: "Alterar arquivos", ru: "Изменить файлы", zh: "更改文件"
        )
    }

    static func chatApprovalAppAccess(_ l: Locale) -> String {
        text(
            l, en: "App access", de: "App-Zugriff", es: "Acceso a la app", fr: "Accès à l’app", ja: "アプリへのアクセス", ko: "앱 접근",
            ptBR: "Acesso ao app", ru: "Доступ к приложению", zh: "应用访问"
        )
    }

    static func chatApprovalAppPermission(_ l: Locale) -> String {
        text(
            l, en: "App permission", de: "App-Berechtigung", es: "Permiso de la app", fr: "Autorisation de l’app",
            ja: "アプリの権限", ko: "앱 권한", ptBR: "Permissão do app", ru: "Разрешение приложения", zh: "应用权限"
        )
    }

    static func chatAllowOnce(_ l: Locale) -> String {
        text(
            l, en: "Allow once", de: "Einmal erlauben", es: "Permitir una vez", fr: "Autoriser une fois", ja: "今回のみ許可",
            ko: "한 번 허용", ptBR: "Permitir uma vez", ru: "Разрешить один раз", zh: "允许一次"
        )
    }

    static func chatAllowSession(_ l: Locale) -> String {
        text(
            l, en: "Allow session", de: "Für Sitzung erlauben", es: "Permitir en la sesión", fr: "Autoriser pour la session",
            ja: "セッション中は許可", ko: "세션 동안 허용", ptBR: "Permitir na sessão", ru: "Разрешить на сеанс", zh: "本次会话允许"
        )
    }

    static func chatAlwaysAllow(_ l: Locale) -> String {
        text(
            l, en: "Always allow", de: "Immer erlauben", es: "Permitir siempre", fr: "Toujours autoriser", ja: "常に許可",
            ko: "항상 허용", ptBR: "Sempre permitir", ru: "Всегда разрешать", zh: "始终允许"
        )
    }

    static func chatDecline(_ l: Locale) -> String {
        text(
            l, en: "Decline", de: "Ablehnen", es: "Rechazar", fr: "Refuser", ja: "拒否", ko: "거절", ptBR: "Recusar",
            ru: "Отклонить", zh: "拒绝"
        )
    }

    static func chatApprovalCancel(_ l: Locale) -> String {
        text(
            l, en: "Cancel", de: "Abbrechen", es: "Cancelar", fr: "Annuler", ja: "キャンセル", ko: "취소", ptBR: "Cancelar",
            ru: "Отмена", zh: "取消"
        )
    }

    static func chatApprovalContinue(_ l: Locale) -> String {
        text(
            l, en: "Continue", de: "Weiter", es: "Continuar", fr: "Continuer", ja: "続行", ko: "계속", ptBR: "Continuar",
            ru: "Продолжить", zh: "继续"
        )
    }

    static func chatApprovalResume(_ l: Locale) -> String {
        text(
            l, en: "Resume", de: "Fortsetzen", es: "Reanudar", fr: "Reprendre", ja: "再開", ko: "다시 시작", ptBR: "Retomar",
            ru: "Возобновить", zh: "恢复"
        )
    }

    static func chatApprovalKeepPaused(_ l: Locale) -> String {
        text(
            l, en: "Keep paused", de: "Pausiert lassen", es: "Mantener en pausa", fr: "Laisser en pause", ja: "一時停止のままにする",
            ko: "일시중지 유지", ptBR: "Manter pausado", ru: "Оставить на паузе", zh: "保持暂停"
        )
    }

    static func chatApprovalCheckAgain(_ l: Locale) -> String {
        text(
            l, en: "Check again", de: "Erneut prüfen", es: "Comprobar de nuevo", fr: "Vérifier à nouveau", ja: "再確認",
            ko: "다시 확인", ptBR: "Verificar novamente", ru: "Проверить снова", zh: "重新检查"
        )
    }

    static func chatApprovalNotNow(_ l: Locale) -> String {
        text(
            l, en: "Not now", de: "Nicht jetzt", es: "Ahora no", fr: "Pas maintenant", ja: "後で", ko: "나중에",
            ptBR: "Agora não", ru: "Не сейчас", zh: "暂不"
        )
    }

    static func chatWhyAsked(_ l: Locale) -> String {
        text(
            l, en: "Why am I being asked this?", de: "Warum werde ich das gefragt?", es: "¿Por qué me preguntan esto?",
            fr: "Pourquoi me demande-t-on cela ?", ja: "なぜ確認されるのですか？", ko: "왜 이런 확인을 요청하나요?",
            ptBR: "Por que estão me perguntando isso?", ru: "Почему меня об этом спрашивают?", zh: "为什么会询问我？"
        )
    }

    static func chatFullAccessAskRule(_ l: Locale) -> String {
        text(
            l,
            en: "Full access skips approvals, but an ask rule in the agent's own settings matches this action, so it still asks. Remove or narrow that rule to stop these prompts.",
            de: "Vollzugriff überspringt Genehmigungen, aber eine Nachfrageregel in den Einstellungen des Agenten passt auf diese Aktion, deshalb fragt er trotzdem. Entferne oder verenge die Regel, um diese Rückfragen zu beenden.",
            es: "El acceso completo omite las aprobaciones, pero una regla de consulta en los ajustes del propio agente coincide con esta acción, así que sigue preguntando. Elimina o limita esa regla para detener estos avisos.",
            fr: "L’accès complet ignore les approbations, mais une règle de demande dans les réglages de l’agent correspond à cette action, il demande donc quand même. Supprimez ou restreignez cette règle pour arrêter ces demandes.",
            ja: "フルアクセスでは承認が省略されますが、エージェント自身の設定にある確認ルールがこの操作に一致するため、確認を求めます。この確認を止めるには、ルールを削除するか範囲を絞ってください。",
            ko: "전체 접근은 승인을 건너뛰지만, 에이전트 자체 설정의 확인 규칙이 이 작업에 해당해 계속 확인을 요청합니다. 이 요청을 멈추려면 해당 규칙을 삭제하거나 범위를 좁히세요.",
            ptBR: "O acesso total dispensa aprovações, mas uma regra de confirmação nas configurações do próprio agente corresponde a esta ação, por isso ele ainda pergunta. Remova ou restrinja essa regra para parar esses avisos.",
            ru: "Полный доступ пропускает одобрения, но правило запроса в настройках самого агента подходит под это действие, поэтому он всё равно спрашивает. Удалите или сузьте это правило, чтобы запросы прекратились.",
            zh: "完全访问会跳过审批，但代理自身设置中的询问规则匹配此操作，因此仍会询问。删除或缩小该规则即可停止此类提示。"
        )
    }

    static func chatFullAccessSafetyCheck(_ l: Locale) -> String {
        text(
            l,
            en: "Full access skips approvals, but the agent still stops for a few safety checks of its own that no setting can skip, such as a delete whose path it can't verify. GOAT can't turn these off, so check the request and approve it if it's what you expect.",
            de: "Vollzugriff überspringt Genehmigungen, aber der Agent hält weiterhin für einige eigene Sicherheitsprüfungen an, die keine Einstellung überspringen kann, etwa ein Löschen, dessen Pfad er nicht prüfen kann. GOAT kann diese nicht abschalten. Prüfe die Anfrage und genehmige sie, wenn sie deinen Erwartungen entspricht.",
            es: "El acceso completo omite las aprobaciones, pero el agente aún se detiene en algunas comprobaciones de seguridad propias que ningún ajuste puede omitir, como un borrado cuya ruta no puede verificar. GOAT no puede desactivarlas, así que revisa la solicitud y apruébala si es lo que esperas.",
            fr: "L’accès complet ignore les approbations, mais l’agent s’arrête toujours pour quelques vérifications de sécurité qui lui sont propres et qu’aucun réglage ne peut ignorer, comme une suppression dont il ne peut pas vérifier le chemin. GOAT ne peut pas les désactiver, vérifiez donc la demande et approuvez-la si elle correspond à vos attentes.",
            ja: "フルアクセスでは承認が省略されますが、パスを検証できない削除など、どの設定でも省略できないエージェント独自の安全確認では停止します。GOAT ではこれを無効にできないため、内容を確認し、想定どおりなら承認してください。",
            ko: "전체 접근은 승인을 건너뛰지만, 경로를 확인할 수 없는 삭제처럼 어떤 설정으로도 건너뛸 수 없는 에이전트 자체의 안전 확인에서는 멈춥니다. GOAT에서 끌 수 없으므로 요청을 확인하고 예상한 내용이면 승인하세요.",
            ptBR: "O acesso total dispensa aprovações, mas o agente ainda para em algumas verificações de segurança próprias que nenhuma configuração pode pular, como uma exclusão cujo caminho ele não consegue verificar. O GOAT não pode desativá-las, então confira a solicitação e aprove se for o que você espera.",
            ru: "Полный доступ пропускает одобрения, но агент всё же останавливается на нескольких собственных проверках безопасности, которые не отключить настройками, например при удалении по пути, который он не может проверить. GOAT не может их отключить, поэтому проверьте запрос и одобрите, если он ожидаемый.",
            zh: "完全访问会跳过审批，但代理仍会因自身的少数安全检查而暂停，任何设置都无法跳过，例如无法验证路径的删除操作。GOAT 无法关闭这些检查，请查看请求，若符合预期再批准。"
        )
    }

    static func chatApprovalFrom(_ title: String, _ l: Locale) -> String {
        text(
            l, en: "Approval from \(title)", de: "Genehmigung für \(title)", es: "Aprobación de \(title)",
            fr: "Approbation demandée par \(title)", ja: "\(title) からの承認依頼", ko: "\(title)의 승인 요청",
            ptBR: "Aprovação de \(title)", ru: "Одобрение: \(title)", zh: "来自 \(title) 的审批请求"
        )
    }

    static func chatApprovalFromThisChat(_ l: Locale) -> String {
        text(
            l, en: "Approval from this chat", de: "Genehmigung aus diesem Chat", es: "Aprobación de este chat",
            fr: "Approbation demandée par ce chat", ja: "このチャットからの承認依頼", ko: "이 채팅의 승인 요청", ptBR: "Aprovação deste chat",
            ru: "Одобрение из этого чата", zh: "来自此聊天的审批请求"
        )
    }

    static func chatApprovalCannotRespond(_ l: Locale) -> String {
        text(
            l, en: "This connection cannot respond to approvals.",
            de: "Diese Verbindung kann nicht auf Genehmigungen antworten.",
            es: "Esta conexión no puede responder a aprobaciones.",
            fr: "Cette connexion ne peut pas répondre aux approbations.", ja: "この接続では承認に応答できません。",
            ko: "이 연결에서는 승인에 응답할 수 없습니다.", ptBR: "Esta conexão não pode responder a aprovações.",
            ru: "Это подключение не может отвечать на запросы одобрения.", zh: "此连接无法处理审批。"
        )
    }

    static func chatApprovalWaiting(_ l: Locale) -> String {
        text(
            l, en: "Waiting for thread update…", de: "Warten auf Thread-Aktualisierung…",
            es: "Esperando la actualización del hilo…", fr: "En attente de la mise à jour de la conversation…",
            ja: "スレッドの更新を待っています…", ko: "스레드 업데이트 대기 중…", ptBR: "Aguardando atualização da conversa…",
            ru: "Ожидание обновления треда…", zh: "正在等待线程更新…"
        )
    }

    static func chatApprovalSubmitFailed(_ l: Locale) -> String {
        text(
            l, en: "Failed to submit approval decision.", de: "Die Genehmigungsentscheidung konnte nicht gesendet werden.",
            es: "No se pudo enviar la decisión de aprobación.", fr: "Impossible d’envoyer la décision d’approbation.",
            ja: "承認の判断を送信できませんでした。", ko: "승인 결정을 보내지 못했습니다.", ptBR: "Não foi possível enviar a decisão de aprovação.",
            ru: "Не удалось отправить решение об одобрении.", zh: "无法提交审批决定。"
        )
    }

    static func chatSignInRequired(_ l: Locale) -> String {
        text(
            l, en: "Sign-in required", de: "Anmeldung erforderlich", es: "Se requiere iniciar sesión",
            fr: "Connexion requise", ja: "サインインが必要", ko: "로그인 필요", ptBR: "Login necessário", ru: "Требуется вход",
            zh: "需要登录"
        )
    }

    static func chatSignIn(_ l: Locale) -> String {
        text(
            l, en: "Sign in", de: "Anmelden", es: "Iniciar sesión", fr: "Se connecter", ja: "サインイン", ko: "로그인",
            ptBR: "Entrar", ru: "Войти", zh: "登录"
        )
    }

    static func chatComputerUsePaused(_ l: Locale) -> String {
        text(
            l, en: "Computer use paused", de: "Computersteuerung pausiert", es: "Control del equipo en pausa",
            fr: "Contrôle de l’ordinateur en pause", ja: "コンピューター操作を一時停止中", ko: "컴퓨터 사용 일시중지됨",
            ptBR: "Uso do computador pausado", ru: "Управление компьютером приостановлено", zh: "电脑操作已暂停"
        )
    }

    static func chatComputerUseResume(_ l: Locale) -> String {
        text(
            l, en: "Resume computer use", de: "Computersteuerung fortsetzen", es: "Reanudar el control del equipo",
            fr: "Reprendre le contrôle de l’ordinateur", ja: "コンピューター操作を再開", ko: "컴퓨터 사용 다시 시작",
            ptBR: "Retomar o uso do computador", ru: "Возобновить управление компьютером", zh: "恢复电脑操作"
        )
    }

    static func chatComputerUsePermission(_ l: Locale) -> String {
        text(
            l, en: "Computer use permission", de: "Berechtigung zur Computersteuerung", es: "Permiso de control del equipo",
            fr: "Autorisation de contrôle de l’ordinateur", ja: "コンピューター操作の権限", ko: "컴퓨터 사용 권한",
            ptBR: "Permissão de uso do computador", ru: "Разрешение на управление компьютером", zh: "电脑操作权限"
        )
    }

    static func chatPermissionRequired(_ l: Locale) -> String {
        text(
            l, en: "Permission required", de: "Berechtigung erforderlich", es: "Se requiere permiso",
            fr: "Autorisation requise", ja: "権限が必要", ko: "권한 필요", ptBR: "Permissão necessária", ru: "Требуется разрешение",
            zh: "需要权限"
        )
    }

    static func chatComputerUseApproval(_ l: Locale) -> String {
        text(
            l, en: "Computer use approval", de: "Genehmigung zur Computersteuerung", es: "Aprobación de control del equipo",
            fr: "Approbation du contrôle de l’ordinateur", ja: "コンピューター操作の承認", ko: "컴퓨터 사용 승인",
            ptBR: "Aprovação de uso do computador", ru: "Одобрение управления компьютером", zh: "电脑操作审批"
        )
    }

    static func chatComputerUse(_ l: Locale) -> String {
        text(
            l, en: "Computer use", de: "Computersteuerung", es: "Control del equipo", fr: "Contrôle de l’ordinateur",
            ja: "コンピューター操作", ko: "컴퓨터 사용", ptBR: "Uso do computador", ru: "Управление компьютером", zh: "电脑操作"
        )
    }

    static func chatApprovalNeeded(_ l: Locale) -> String {
        text(
            l, en: "Approval needed", de: "Genehmigung nötig", es: "Se necesita aprobación", fr: "Approbation requise",
            ja: "承認が必要", ko: "승인 필요", ptBR: "Aprovação necessária", ru: "Нужно одобрение", zh: "需要审批"
        )
    }

    static func chatHiddenOneCharacter(_ count: String, _ l: Locale) -> String {
        text(
            l, en: "… \(count) character in the middle is not shown. The text ends with:",
            de: "… Ausgeblendete Zeichen in der Mitte: \(count). Der Text endet mit:",
            es: "… Caracteres ocultos en el medio: \(count). El texto termina así:",
            fr: "… Caractères masqués au milieu : \(count). Le texte se termine par :",
            ja: "… 中間の \(count) 文字は表示されていません。末尾は次のとおりです。", ko: "… 중간의 \(count)자는 표시되지 않습니다. 끝부분은 다음과 같습니다.",
            ptBR: "… Caracteres ocultos no meio: \(count). O texto termina com:",
            ru: "… Скрыто символов в середине: \(count). Текст заканчивается так:", zh: "… 中间有 \(count) 个字符未显示。文本结尾为："
        )
    }

    static func chatHiddenCharacters(_ count: String, _ l: Locale) -> String {
        text(
            l, en: "… \(count) characters in the middle are not shown. The text ends with:",
            de: "… Ausgeblendete Zeichen in der Mitte: \(count). Der Text endet mit:",
            es: "… Caracteres ocultos en el medio: \(count). El texto termina así:",
            fr: "… Caractères masqués au milieu : \(count). Le texte se termine par :",
            ja: "… 中間の \(count) 文字は表示されていません。末尾は次のとおりです。", ko: "… 중간의 \(count)자는 표시되지 않습니다. 끝부분은 다음과 같습니다.",
            ptBR: "… Caracteres ocultos no meio: \(count). O texto termina com:",
            ru: "… Скрыто символов в середине: \(count). Текст заканчивается так:", zh: "… 中间有 \(count) 个字符未显示。文本结尾为："
        )
    }
}
