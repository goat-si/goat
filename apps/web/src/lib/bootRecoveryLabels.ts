import { resolveLocale } from "@goat/client-runtime/locales";
import { CLIENT_SETTINGS_STORAGE_KEY } from "../clientSettingsStorageKey";

// Startup recovery must work even when the application and its translation chunks cannot load.
const labels = {
  en: {
    title: "GOAT failed to start",
    offline: "This browser appears to be offline. Check the connection, then reload.",
    reason: "We are not sure why. Try a reload first.",
    reload: "Reload",
    triage:
      "Run this on the computer that runs GOAT. Your agent can check the local logs and help you file a bug report.",
    reinstall: "Download and reinstall GOAT",
    nightly: "Download and reinstall the latest nightly build",
    download: "Download update",
    downloading: "Downloading update ({percent}%)",
    restart: "Restart to update",
    downloadFailed: "The update download failed. Try Download update again.",
    installFailed: "The update install failed. Try Restart to update again.",
    copyDetails: "Copy error details",
    moreOptions: "More options if it keeps failing",
    copied: "Copied",
    announced: "Copied to clipboard.",
    privacy: "Details may include local file paths and names. Check before sharing.",
    copyCommand: "Copy command",
    report: "File a bug report on GitHub",
    copyBlocked: "Copy was blocked. The text is selected so you can copy it manually.",
    copyHint: "Press {shortcut} to copy",
  },
  de: {
    title: "GOAT konnte nicht gestartet werden",
    offline: "Der Browser scheint offline zu sein. Prüfe die Verbindung und lade die Seite neu.",
    reason: "Die Ursache ist unbekannt. Versuche zunächst, die Seite neu zu laden.",
    reload: "Neu laden",
    triage:
      "Führe dies auf dem Computer aus, auf dem GOAT läuft. Dein Agent kann die lokalen Protokolle prüfen und dir helfen, einen Fehlerbericht zu erstellen.",
    reinstall: "GOAT herunterladen und neu installieren",
    nightly: "Aktuellen Nightly-Build herunterladen und neu installieren",
    download: "Update herunterladen",
    downloading: "Update wird heruntergeladen ({percent} %)",
    restart: "Zum Aktualisieren neu starten",
    downloadFailed:
      "Das Update konnte nicht heruntergeladen werden. Versuche erneut, es herunterzuladen.",
    installFailed:
      "Das Update konnte nicht installiert werden. Versuche erneut, zur Aktualisierung neu zu starten.",
    copyDetails: "Fehlerdetails kopieren",
    moreOptions: "Weitere Optionen bei wiederholtem Fehler",
    copied: "Kopiert",
    announced: "In die Zwischenablage kopiert.",
    privacy: "Die Details können lokale Dateipfade und Namen enthalten. Prüfe sie vor dem Teilen.",
    copyCommand: "Befehl kopieren",
    report: "Fehler auf GitHub melden",
    copyBlocked: "Kopieren wurde blockiert. Der Text ist zum manuellen Kopieren markiert.",
    copyHint: "Zum Kopieren {shortcut} drücken",
  },
  es: {
    title: "No se pudo iniciar GOAT",
    offline: "El navegador parece estar sin conexión. Comprueba la conexión y recarga la página.",
    reason: "Se desconoce la causa. Primero intenta recargar la página.",
    reload: "Recargar",
    triage:
      "Ejecuta esto en el equipo donde se ejecuta GOAT. Tu agente puede revisar los registros locales y ayudarte a informar del error.",
    reinstall: "Descargar y reinstalar GOAT",
    nightly: "Descargar y reinstalar la última compilación nocturna",
    download: "Descargar actualización",
    downloading: "Descargando actualización ({percent} %)",
    restart: "Reiniciar para actualizar",
    downloadFailed: "No se pudo descargar la actualización. Vuelve a intentar descargarla.",
    installFailed:
      "No se pudo instalar la actualización. Vuelve a intentar reiniciar para actualizar.",
    copyDetails: "Copiar detalles del error",
    moreOptions: "Más opciones si el error persiste",
    copied: "Copiado",
    announced: "Copiado al portapapeles.",
    privacy:
      "Los detalles pueden incluir nombres y rutas de archivos locales. Revísalos antes de compartirlos.",
    copyCommand: "Copiar comando",
    report: "Informar de un error en GitHub",
    copyBlocked:
      "Se bloqueó la copia. El texto está seleccionado para que puedas copiarlo manualmente.",
    copyHint: "Pulsa {shortcut} para copiar",
  },
  fr: {
    title: "Échec du démarrage de GOAT",
    offline: "Le navigateur semble hors ligne. Vérifiez la connexion, puis rechargez la page.",
    reason: "La cause est inconnue. Essayez d’abord de recharger la page.",
    reload: "Recharger",
    triage:
      "Exécutez cette commande sur l’ordinateur qui héberge GOAT. Votre agent peut consulter les journaux locaux et vous aider à signaler le bug.",
    reinstall: "Télécharger et réinstaller GOAT",
    nightly: "Télécharger et réinstaller la dernière version nocturne",
    download: "Télécharger la mise à jour",
    downloading: "Téléchargement de la mise à jour ({percent} %)",
    restart: "Redémarrer pour mettre à jour",
    downloadFailed: "Le téléchargement de la mise à jour a échoué. Réessayez de la télécharger.",
    installFailed:
      "L’installation de la mise à jour a échoué. Essayez à nouveau de redémarrer pour mettre à jour.",
    copyDetails: "Copier les détails de l’erreur",
    moreOptions: "Plus d’options si le problème persiste",
    copied: "Copié",
    announced: "Copié dans le presse-papiers.",
    privacy:
      "Les détails peuvent contenir des noms et chemins de fichiers locaux. Vérifiez-les avant de les partager.",
    copyCommand: "Copier la commande",
    report: "Signaler un bug sur GitHub",
    copyBlocked:
      "La copie a été bloquée. Le texte est sélectionné pour que vous puissiez le copier manuellement.",
    copyHint: "Appuyez sur {shortcut} pour copier",
  },
  ja: {
    title: "GOAT を起動できませんでした",
    offline: "ブラウザーがオフラインのようです。接続を確認してから再読み込みしてください。",
    reason: "原因は不明です。まず再読み込みをお試しください。",
    reload: "再読み込み",
    triage:
      "GOAT を実行しているコンピューターでこのコマンドを実行してください。エージェントがローカルログを確認し、不具合の報告をお手伝いします。",
    reinstall: "GOAT をダウンロードして再インストール",
    nightly: "最新のナイトリービルドをダウンロードして再インストール",
    download: "アップデートをダウンロード",
    downloading: "アップデートをダウンロード中（{percent}%）",
    restart: "再起動してアップデート",
    downloadFailed: "アップデートのダウンロードに失敗しました。もう一度ダウンロードしてください。",
    installFailed: "アップデートのインストールに失敗しました。もう一度再起動して更新してください。",
    copyDetails: "エラーの詳細をコピー",
    moreOptions: "問題が続く場合のその他の対応",
    copied: "コピーしました",
    announced: "クリップボードにコピーしました。",
    privacy:
      "詳細にはローカルファイルのパスや名前が含まれる場合があります。共有する前に確認してください。",
    copyCommand: "コマンドをコピー",
    report: "GitHub で不具合を報告",
    copyBlocked: "コピーがブロックされました。選択されたテキストを手動でコピーできます。",
    copyHint: "{shortcut} でコピー",
  },
  ko: {
    title: "GOAT를 시작하지 못했습니다",
    offline: "브라우저가 오프라인인 것 같습니다. 연결을 확인한 후 새로고침하세요.",
    reason: "원인을 알 수 없습니다. 먼저 새로고침해 보세요.",
    reload: "새로고침",
    triage:
      "GOAT가 실행되는 컴퓨터에서 이 명령을 실행하세요. 에이전트가 로컬 로그를 확인하고 버그 신고를 도와줄 수 있습니다.",
    reinstall: "GOAT 다운로드 및 재설치",
    nightly: "최신 나이틀리 빌드 다운로드 및 재설치",
    download: "업데이트 다운로드",
    downloading: "업데이트 다운로드 중({percent}%)",
    restart: "다시 시작하여 업데이트",
    downloadFailed: "업데이트 다운로드에 실패했습니다. 다시 다운로드해 보세요.",
    installFailed: "업데이트 설치에 실패했습니다. 다시 시작하여 업데이트해 보세요.",
    copyDetails: "오류 세부 정보 복사",
    moreOptions: "오류가 계속될 때 사용할 수 있는 옵션",
    copied: "복사됨",
    announced: "클립보드에 복사했습니다.",
    privacy: "세부 정보에 로컬 파일 경로와 이름이 포함될 수 있습니다. 공유하기 전에 확인하세요.",
    copyCommand: "명령 복사",
    report: "GitHub에 버그 신고",
    copyBlocked: "복사가 차단되었습니다. 선택된 텍스트를 직접 복사하세요.",
    copyHint: "{shortcut} 키로 복사",
  },
  "pt-BR": {
    title: "Não foi possível iniciar o GOAT",
    offline: "O navegador parece estar offline. Verifique a conexão e recarregue a página.",
    reason: "A causa é desconhecida. Tente recarregar a página primeiro.",
    reload: "Recarregar",
    triage:
      "Execute este comando no computador em que o GOAT está em execução. Seu agente pode verificar os logs locais e ajudar a relatar o erro.",
    reinstall: "Baixar e reinstalar o GOAT",
    nightly: "Baixar e reinstalar a versão nightly mais recente",
    download: "Baixar atualização",
    downloading: "Baixando atualização ({percent}%)",
    restart: "Reiniciar para atualizar",
    downloadFailed: "Falha ao baixar a atualização. Tente baixá-la novamente.",
    installFailed: "Falha ao instalar a atualização. Tente reiniciar para atualizar novamente.",
    copyDetails: "Copiar detalhes do erro",
    moreOptions: "Mais opções se a falha persistir",
    copied: "Copiado",
    announced: "Copiado para a área de transferência.",
    privacy:
      "Os detalhes podem incluir nomes e caminhos de arquivos locais. Verifique antes de compartilhar.",
    copyCommand: "Copiar comando",
    report: "Relatar um erro no GitHub",
    copyBlocked:
      "A cópia foi bloqueada. O texto está selecionado para que você possa copiá-lo manualmente.",
    copyHint: "Pressione {shortcut} para copiar",
  },
  ru: {
    title: "Не удалось запустить GOAT",
    offline: "Похоже, браузер не в сети. Проверьте подключение и перезагрузите страницу.",
    reason: "Причина неизвестна. Сначала попробуйте перезагрузить страницу.",
    reload: "Перезагрузить",
    triage:
      "Выполните эту команду на компьютере, где работает GOAT. Агент сможет проверить локальные журналы и помочь составить отчёт об ошибке.",
    reinstall: "Скачать и переустановить GOAT",
    nightly: "Скачать и переустановить последнюю ночную сборку",
    download: "Скачать обновление",
    downloading: "Загрузка обновления ({percent} %)",
    restart: "Перезапустить для обновления",
    downloadFailed: "Не удалось скачать обновление. Попробуйте скачать его ещё раз.",
    installFailed:
      "Не удалось установить обновление. Попробуйте ещё раз перезапустить приложение для обновления.",
    copyDetails: "Скопировать сведения об ошибке",
    moreOptions: "Дополнительные действия при повторном сбое",
    copied: "Скопировано",
    announced: "Скопировано в буфер обмена.",
    privacy:
      "Сведения могут содержать локальные пути и имена файлов. Проверьте их перед отправкой.",
    copyCommand: "Скопировать команду",
    report: "Сообщить об ошибке на GitHub",
    copyBlocked: "Копирование заблокировано. Выделенный текст можно скопировать вручную.",
    copyHint: "Нажмите {shortcut}, чтобы скопировать",
  },
  zh: {
    title: "GOAT 启动失败",
    offline: "浏览器似乎已离线。请检查网络连接后重新加载。",
    reason: "原因尚不明确。请先尝试重新加载。",
    reload: "重新加载",
    triage: "请在运行 GOAT 的计算机上执行此命令。智能体可以检查本地日志，协助你提交问题报告。",
    reinstall: "下载并重新安装 GOAT",
    nightly: "下载并重新安装最新每夜构建版",
    download: "下载更新",
    downloading: "正在下载更新（{percent}%）",
    restart: "重启以更新",
    downloadFailed: "更新下载失败。请再次尝试下载更新。",
    installFailed: "更新安装失败。请再次尝试重启以更新。",
    copyDetails: "复制错误详情",
    moreOptions: "问题持续时的更多选项",
    copied: "已复制",
    announced: "已复制到剪贴板。",
    privacy: "详情可能包含本地文件的路径和名称，请先检查再分享。",
    copyCommand: "复制命令",
    report: "在 GitHub 上报告问题",
    copyBlocked: "复制已被阻止。文本已选中，可手动复制。",
    copyHint: "按 {shortcut} 复制",
  },
};

function browserLanguageSetting() {
  let language = "system";
  try {
    const saved: unknown = JSON.parse(
      window.localStorage.getItem(CLIENT_SETTINGS_STORAGE_KEY) ?? "null",
    );
    if (
      typeof saved === "object" &&
      saved !== null &&
      "language" in saved &&
      typeof saved.language === "string"
    ) {
      language = saved.language;
    }
  } catch {
    // Storage can be blocked or corrupt on the recovery page.
  }
  return language;
}

export function bootRecoveryLabels(language = browserLanguageSetting()) {
  const locale = resolveLocale(language, navigator.languages, Object.keys(labels), "en");
  return labels[locale as keyof typeof labels];
}
