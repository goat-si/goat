// Shared by the desktop inspector, web and the native task sheet.
const languages = ["en", "ko", "de", "es", "fr", "ja", "pt", "ru", "zh"] as const;
const phrases = {
  started: ["Task started","작업 시작됨","Aufgabe gestartet","Tarea iniciada","Tâche démarrée","タスク開始","Tarefa iniciada","Задача запущена","任务已开始"],
  preparing: ["Getting ready","준비하는 중","Vorbereitung läuft","Preparando","Préparation en cours","準備中","Preparando","Подготовка","正在准备"],
  research: ["Gathering information","자료 찾아보는 중","Informationen sammeln","Buscando información","Recherche d’informations","資料を調査中","Buscando informações","Сбор информации","正在查找资料"],
  researched: ["Information gathered","자료 조사함","Informationen gesammelt","Información recopilada","Informations recueillies","資料を収集済み","Informações reunidas","Информация собрана","已收集资料"],
  document: ["Creating the document","문서 만드는 중","Dokument erstellen","Creando el documento","Création du document","文書を作成中","Criando o documento","Создание документа","正在制作文档"],
  created: ["Document created","문서 생성됨","Dokument erstellt","Documento creado","Document créé","文書を作成済み","Documento criado","Документ создан","文档已生成"],
  checking: ["Checking the result","확인 및 마무리 중","Ergebnis prüfen","Revisando el resultado","Vérification du résultat","結果を確認中","Conferindo o resultado","Проверка результата","正在核对结果"],
  checked: ["Result checked","결과 확인함","Ergebnis geprüft","Resultado revisado","Résultat vérifié","結果を確認済み","Resultado conferido","Результат проверен","已核对结果"],
  working: ["Working","작업 중","In Arbeit","En curso","En cours","作業中","Em andamento","В работе","进行中"],
  worked: ["Step finished","단계 마침","Schritt beendet","Paso terminado","Étape terminée","ステップ終了","Etapa concluída","Этап завершён","步骤已结束"],
  completed: ["Completed","완료","Abgeschlossen","Completada","Terminée","完了","Concluída","Готово","已完成"],
  waiting: ["Waiting for you","응답 대기 중","Antwort ausstehend","Esperando tu respuesta","En attente de votre réponse","応答待ち","Aguardando sua resposta","Нужен ваш ответ","等待你的回复"],
  failed: ["Couldn’t finish","완료하지 못함","Fehlgeschlagen","No se pudo terminar","Échec de la tâche","完了できませんでした","Não foi possível concluir","Не удалось завершить","未能完成"],
  stopped: ["Stopped","중지됨","Angehalten","Detenida","Arrêtée","停止済み","Interrompida","Остановлено","已停止"],
  unknown: ["Status unavailable","상태 확인 불가","Status nicht verfügbar","Estado no disponible","État indisponible","状態を確認できません","Status indisponível","Статус недоступен","状态不可用"],
  details: ["Details","세부 기록","Details","Detalles","Détails","詳細","Detalhes","Подробности","详细记录"],
  result: ["Result","결과","Ergebnis","Resultado","Résultat","結果","Resultado","Результат","结果"],
  note: ["View only · Ask for changes in the bot chat","진행 상황 보기 전용 · 봇 대화에서 추가 요청 가능","Nur Ansicht · Änderungen im Bot-Chat anfragen","Solo lectura · Pide cambios en el chat del bot","Lecture seule · Demandez des modifications dans le chat du bot","閲覧のみ · 追加の依頼はボットのチャットで","Somente leitura · Peça alterações no chat do bot","Только просмотр · Изменения можно запросить в чате с ботом","仅供查看 · 可在机器人对话中提出其他要求"],
  pin: ["Pin","고정","Anheften","Fijar","Épingler","固定","Fixar","Закрепить","置顶"],
  unpin: ["Unpin","고정 해제","Lösen","Desfijar","Désépingler","固定解除","Desafixar","Открепить","取消置顶"],
  done: ["Mark done","완료로 표시","Als erledigt markieren","Marcar como hecha","Marquer comme terminée","完了にする","Marcar como concluída","Отметить выполненной","标记完成"],
  reopen: ["Reopen","다시 열기","Wieder öffnen","Reabrir","Rouvrir","再開","Reabrir","Открыть снова","重新打开"],
  back: ["Back","뒤로","Zurück","Volver","Retour","戻る","Voltar","Назад","返回"],
  close: ["Close","닫기","Schließen","Cerrar","Fermer","閉じる","Fechar","Закрыть","关闭"],
  upcoming: ["Planned","예정","Geplant","Pendiente","Prévue","予定","Planejada","Запланировано","待处理"],
  count: ["Actions","작업 횟수","Aktionen","Acciones","Actions","操作数","Ações","Действия","操作次数"],
  loadError: ["Couldn’t load activity","진행 기록을 불러오지 못했어요","Aktivität nicht geladen","No se pudo cargar la actividad","Activité indisponible","履歴を読み込めませんでした","Não foi possível carregar a atividade","Не удалось загрузить действия","无法加载活动"],
  offline: ["Offline","오프라인","Offline","Sin conexión","Hors ligne","オフライン","Offline","Нет подключения","离线"],
} as const;

type Copy = Record<keyof typeof phrases, string>;
const catalogs = languages.map((_, index) =>
  Object.fromEntries(Object.entries(phrases).map(([key, values]) => [key, values[index]])) as Copy,
);

const english = Object.fromEntries(Object.entries(phrases).map(([key, values]) => [key, values[0]])) as Copy;

export function generalWorkCopy(locale: string): Copy {
  const index = languages.findIndex(code => code === locale.toLowerCase().split(/[-_]/u)[0]);
  return catalogs[index] ?? english;
}
