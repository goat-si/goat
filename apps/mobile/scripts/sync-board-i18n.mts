import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { hashSource } from "generaltranslation/id";
import { extractIcuPlaceholders } from "../src/i18n/catalogScanner.test-support.ts";

export const locales = ["ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"] as const;
type Locale = (typeof locales)[number];
type Row = readonly [string, ...string[]];
// Columns: source, Korean, Japanese, Chinese, German, Spanish, French, Brazilian Portuguese, Russian.
export const translations: readonly Row[] = [
  ["All", "전체", "すべて", "全部", "Alle", "Todos", "Tous", "Todos", "Все"],
  ["Channels", "채널", "チャンネル", "频道", "Kanäle", "Canales", "Canaux", "Canais", "Каналы"],
  ["Working", "작업 중", "作業中", "工作中", "Aktiv", "Trabajando", "En cours", "Trabalhando", "В работе"],
  ["Waiting", "대기 중", "待機中", "等待中", "Wartet", "En espera", "En attente", "Aguardando", "Ожидание"],
  ["Done", "완료", "完了", "已完成", "Erledigt", "Completado", "Terminé", "Concluído", "Готово"],
  ["Muted", "알림 꺼짐", "ミュート中", "已静音", "Stumm", "Silenciado", "En sourdine", "Silenciado", "Без уведомлений"],
  ["Members", "멤버", "メンバー", "成员", "Mitglieder", "Miembros", "Membres", "Membros", "Участники"],
  ["#{channel} is archived and read-only.", "#{channel} 채널은 보관되어 읽기만 가능합니다.", "#{channel} はアーカイブ済みで、読み取り専用です。", "#{channel} 已归档，仅供查看。", "#{channel} ist archiviert und schreibgeschützt.", "#{channel} está archivado y es de solo lectura.", "#{channel} est archivé et en lecture seule.", "#{channel} está arquivado e é somente leitura.", "Канал #{channel} в архиве и доступен только для чтения."],
  ["No updates in #{channel}. Select All to see other channels.", "#{channel}에 소식이 없습니다. 전체를 눌러 다른 채널을 확인하세요.", "#{channel} に更新はありません。「すべて」で他のチャンネルを確認できます。", "#{channel} 暂无动态。选择“全部”查看其他频道。", "Keine Beiträge in #{channel}. Wähle „Alle“ für andere Kanäle.", "No hay novedades en #{channel}. Elige Todos para ver otros canales.", "Aucune activité dans #{channel}. Sélectionnez Tous pour voir les autres canaux.", "Sem novidades em #{channel}. Selecione Todos para ver outros canais.", "В #{channel} пока пусто. Выберите «Все», чтобы увидеть другие каналы."],
  ["Board", "보드", "ボード", "看板", "Board", "Tablero", "Tableau", "Quadro", "Доска"],
  [
    "Open board",
    "보드 열기",
    "ボードを開く",
    "打开看板",
    "Board öffnen",
    "Abrir tablero",
    "Ouvrir le tableau",
    "Abrir quadro",
    "Открыть доску",
  ],
  [
    "Close board",
    "보드 닫기",
    "ボードを閉じる",
    "关闭看板",
    "Board schließen",
    "Cerrar tablero",
    "Fermer le tableau",
    "Fechar quadro",
    "Закрыть доску",
  ],
  ["Goal", "목표", "目標", "目标", "Ziel", "Objetivo", "Objectif", "Objetivo", "Цель"],
  [
    "Outcomes",
    "결과",
    "成果",
    "成果",
    "Ergebnisse",
    "Resultados",
    "Résultats",
    "Resultados",
    "Результаты",
  ],
  [
    "Add outcome",
    "결과 추가",
    "成果を追加",
    "添加成果",
    "Ergebnis hinzufügen",
    "Añadir resultado",
    "Ajouter un résultat",
    "Adicionar resultado",
    "Добавить результат",
  ],
  [
    "Show all outcomes",
    "모든 결과 보기",
    "すべての成果を表示",
    "显示所有成果",
    "Alle Ergebnisse anzeigen",
    "Mostrar todos los resultados",
    "Afficher tous les résultats",
    "Mostrar todos os resultados",
    "Показать все результаты",
  ],
  [
    "Needs you",
    "확인이 필요해요",
    "確認が必要",
    "需要你处理",
    "Deine Aufmerksamkeit ist gefragt",
    "Requiere tu atención",
    "Nécessite votre attention",
    "Precisa de você",
    "Требует внимания",
  ],
  [
    "Nothing needs your attention.",
    "확인이 필요한 항목이 없어요.",
    "確認が必要な項目はありません。",
    "没有需要你处理的事项。",
    "Nichts benötigt deine Aufmerksamkeit.",
    "Nada requiere tu atención.",
    "Rien ne nécessite votre attention.",
    "Nada precisa da sua atenção.",
    "Нет задач, требующих вашего внимания.",
  ],
  ["Resolve", "해결", "解決済みにする", "标记已解决", "Erledigt", "Resolver", "Résoudre", "Resolver", "Решено"],
  ["Resolving…", "처리 중…", "処理中…", "处理中…", "Wird erledigt…", "Resolviendo…", "Résolution…", "Resolvendo…", "Сохраняем…"],
  ["Clear all", "모두 정리", "すべて片付ける", "全部清除", "Alle entfernen", "Limpiar todos", "Tout effacer", "Limpar tudo", "Очистить всё"],
  [
    "Left or finished · {count}",
    "떠났거나 끝난 멤버 · {count}",
    "退出・完了したメンバー · {count}",
    "已离开或已完成 · {count}",
    "Verlassen oder fertig · {count}",
    "Se fueron o terminaron · {count}",
    "Partis ou terminés · {count}",
    "Saíram ou terminaram · {count}",
    "Ушли или закончили · {count}",
  ],
  ["Left the board", "보드를 떠남", "ボードを退出", "已离开看板", "Hat das Board verlassen", "Dejó el tablero", "A quitté le tableau", "Saiu do quadro", "Покинул доску"],
  ["Finished", "완료함", "完了", "已完成", "Fertig", "Terminó", "Terminé", "Terminou", "Закончил"],
  [
    "Couldn't clear this item. Try again.",
    "이 항목을 정리하지 못했어요. 다시 시도해 주세요.",
    "この項目を片付けられませんでした。もう一度お試しください。",
    "无法清除此项，请重试。",
    "Dieser Eintrag konnte nicht entfernt werden. Bitte erneut versuchen.",
    "No se pudo borrar este elemento. Inténtalo de nuevo.",
    "Impossible d’effacer cet élément. Réessayez.",
    "Não foi possível limpar este item. Tente de novo.",
    "Не удалось убрать этот пункт. Попробуйте ещё раз.",
  ],
  [
    "Update GOAT on the machine that owns this board to clear items from here.",
    "이 보드가 있는 기기의 GOAT를 업데이트하면 여기서 정리할 수 있어요.",
    "このボードがあるマシンの GOAT を更新すると、ここから片付けられます。",
    "请更新该看板所在机器上的 GOAT，才能在这里清除事项。",
    "Aktualisiere GOAT auf dem Rechner mit diesem Board, um hier Einträge zu entfernen.",
    "Actualiza GOAT en el equipo de este tablero para borrar elementos desde aquí.",
    "Mettez à jour GOAT sur la machine de ce tableau pour effacer des éléments d’ici.",
    "Atualize o GOAT na máquina deste quadro para limpar itens daqui.",
    "Обновите GOAT на машине с этой доской, чтобы убирать пункты отсюда.",
  ],
  [
    "Activity",
    "활동",
    "アクティビティ",
    "动态",
    "Aktivität",
    "Actividad",
    "Activité",
    "Atividade",
    "Активность",
  ],
  ["New", "새 항목", "新着", "新内容", "Neu", "Nuevo", "Nouveau", "Novo", "Новое"],
  [
    "Quick steer",
    "빠른 지시",
    "クイック指示",
    "快速指导",
    "Schnellanweisung",
    "Indicación rápida",
    "Consigne rapide",
    "Orientação rápida",
    "Быстрое указание",
  ],
  [
    "Send guidance to {name}",
    "{name}에게 지시 보내기",
    "{name} に指示を送る",
    "向 {name} 发送指导",
    "Anweisung an {name} senden",
    "Enviar indicaciones a {name}",
    "Envoyer une consigne à {name}",
    "Enviar orientação para {name}",
    "Отправить указание участнику {name}",
  ],
  [
    "What should change?",
    "무엇을 바꾸면 될까요?",
    "何を変更しますか？",
    "需要更改什么？",
    "Was soll geändert werden?",
    "¿Qué debería cambiar?",
    "Que faut-il changer ?",
    "O que deve mudar?",
    "Что нужно изменить?",
  ],
  ["Send", "보내기", "送信", "发送", "Senden", "Enviar", "Envoyer", "Enviar", "Отправить"],
  [
    "Hold",
    "일시 중지",
    "一時停止",
    "暂停",
    "Pausieren",
    "Pausar",
    "Mettre en pause",
    "Pausar",
    "Приостановить",
  ],
  [
    "Sending is on hold. Your draft is saved.",
    "전송이 일시 중지됐어요. 작성 중인 내용은 저장됐어요.",
    "送信を一時停止しています。下書きは保存されています。",
    "发送已暂停。草稿已保存。",
    "Das Senden ist pausiert. Dein Entwurf wurde gespeichert.",
    "El envío está en pausa. Tu borrador está guardado.",
    "L’envoi est en pause. Votre brouillon est enregistré.",
    "O envio está pausado. Seu rascunho foi salvo.",
    "Отправка приостановлена. Черновик сохранён.",
  ],
  [
    "Resume",
    "다시 시작",
    "再開",
    "恢复",
    "Fortsetzen",
    "Reanudar",
    "Reprendre",
    "Retomar",
    "Возобновить",
  ],
  [
    "Manage live work",
    "진행 중인 작업 관리",
    "進行中の作業を管理",
    "管理进行中的工作",
    "Laufende Arbeit verwalten",
    "Gestionar trabajo en curso",
    "Gérer le travail en cours",
    "Gerenciar trabalho em andamento",
    "Управление текущей работой",
  ],
  [
    "Open thread",
    "스레드 열기",
    "スレッドを開く",
    "打开线程",
    "Thread öffnen",
    "Abrir hilo",
    "Ouvrir le fil",
    "Abrir conversa",
    "Открыть тред",
  ],
  ["Stop", "중지", "停止", "停止", "Stoppen", "Detener", "Arrêter", "Parar", "Остановить"],
  [
    "Force stop",
    "강제 중지",
    "強制停止",
    "强制停止",
    "Sofort beenden",
    "Forzar detención",
    "Forcer l’arrêt",
    "Forçar parada",
    "Принудительно остановить",
  ],
  [
    "Go to #{seq}",
    "#{seq}로 이동",
    "#{seq} に移動",
    "转到 #{seq}",
    "Zu #{seq} wechseln",
    "Ir a #{seq}",
    "Aller à #{seq}",
    "Ir para #{seq}",
    "Перейти к #{seq}",
  ],
  [
    "This update is unavailable.",
    "이 업데이트를 볼 수 없어요.",
    "この更新は利用できません。",
    "此更新不可用。",
    "Diese Aktualisierung ist nicht verfügbar.",
    "Esta actualización no está disponible.",
    "Cette mise à jour est indisponible.",
    "Esta atualização não está disponível.",
    "Это обновление недоступно.",
  ],
  [
    "Join board",
    "보드에 참여",
    "ボードに参加",
    "加入看板",
    "Board beitreten",
    "Unirse al tablero",
    "Rejoindre le tableau",
    "Participar do quadro",
    "Присоединиться к доске",
  ],
  [
    "Join the board for {title}?",
    "{title}의 보드에 참여할까요?",
    "{title} のボードに参加しますか？",
    "加入 {title} 的看板？",
    "Dem Board für {title} beitreten?",
    "¿Unirse al tablero de {title}?",
    "Rejoindre le tableau de {title} ?",
    "Participar do quadro de {title}?",
    "Присоединиться к доске {title}?",
  ],
  [
    "Handoff details",
    "인계 내용",
    "引き継ぎの詳細",
    "交接详情",
    "Übergabedetails",
    "Detalles del traspaso",
    "Détails du transfert",
    "Detalhes da transferência",
    "Подробности передачи",
  ],
  [
    "This board is read-only.",
    "이 보드는 읽기 전용이에요.",
    "このボードは読み取り専用です。",
    "此看板为只读。",
    "Dieses Board ist schreibgeschützt.",
    "Este tablero es de solo lectura.",
    "Ce tableau est en lecture seule.",
    "Este quadro é somente leitura.",
    "Эта доска доступна только для чтения.",
  ],
  [
    "The plan changed. Review it before saving.",
    "계획이 변경됐어요. 저장하기 전에 확인해 주세요.",
    "プランが変更されました。保存する前に確認してください。",
    "计划已更改。保存前请先检查。",
    "Der Plan wurde geändert. Prüfe ihn vor dem Speichern.",
    "El plan cambió. Revísalo antes de guardar.",
    "Le plan a changé. Vérifiez-le avant d’enregistrer.",
    "O plano mudou. Revise-o antes de salvar.",
    "План изменился. Проверьте его перед сохранением.",
  ],
  [
    "Try again",
    "다시 시도",
    "再試行",
    "重试",
    "Erneut versuchen",
    "Intentar de nuevo",
    "Réessayer",
    "Tentar novamente",
    "Попробовать снова",
  ],
  [
    "External content",
    "외부 콘텐츠",
    "外部コンテンツ",
    "外部内容",
    "Externer Inhalt",
    "Contenido externo",
    "Contenu externe",
    "Conteúdo externo",
    "Внешнее содержимое",
  ],
  [
    "Board update",
    "보드 업데이트",
    "ボードの更新",
    "看板更新",
    "Board-Update",
    "Actualización del tablero",
    "Mise à jour du tableau",
    "Atualização do quadro",
    "Обновление доски",
  ],
  [
    "{count, plural, one {# needs you} other {# need you}}",
    "{count, plural, other {확인 필요 #개}}",
    "{count, plural, other {確認が必要 #件}}",
    "{count, plural, other {# 项需要你处理}}",
    "{count, plural, one {# braucht dich} other {# brauchen dich}}",
    "{count, plural, one {# requiere tu atención} other {# requieren tu atención}}",
    "{count, plural, one {# nécessite votre attention} other {# nécessitent votre attention}}",
    "{count, plural, one {# precisa de você} other {# precisam de você}}",
    "{count, plural, one {# требует внимания} few {# требуют внимания} many {# требуют внимания} other {# требуют внимания}}",
  ],
  [
    "{count} active",
    "{count}개 진행 중",
    "{count} 件進行中",
    "{count} 个进行中",
    "{count} aktiv",
    "{count} activos",
    "{count} actifs",
    "{count} ativos",
    "Активных: {count}",
  ],
];

// German uses the English loanword as the established name for a coordination board.
const identicalAllowed = new Set(["de\0Board"]);
/**
 * GT contexts of strings whose bare key already means something else in the app: "New" is the board's unread
 * divider, while the existing bare "New" key is the create-new action (ko "새로 만들기"). The UI passes the same
 * `$context`.
 */
export const contexts: Readonly<Record<string, string>> = { New: "boardDivider" };
const boardHash = (source: string, context?: string) =>
  hashSource({ source, ...(context === undefined ? {} : { context }), dataFormat: "ICU" });
export function validateTranslation(source: string, locale: string, value: string): void {
  if (typeof value !== "string" || !value.trim())
    throw new Error(`${locale}: empty translation for ${source}`);
  if (value === source && !identicalAllowed.has(`${locale}\0${source}`))
    throw new Error(`${locale}: English copy for ${source}`);
  if (/\b(?:TODO|TBD|FIXME|XXX)\b|\[\[/i.test(value))
    throw new Error(`${locale}: untranslated marker for ${source}`);
  if (
    JSON.stringify(extractIcuPlaceholders(source)) !== JSON.stringify(extractIcuPlaceholders(value))
  )
    throw new Error(`${locale}: ICU placeholder mismatch for ${source}`);
}

export function syncBoardI18n(
  root: string,
  check = false,
  rows: readonly Row[] = translations,
  hash: (source: string, context?: string) => string = boardHash,
) {
  const config = JSON.parse(readFileSync(join(root, "gt.config.json"), "utf8"));
  for (const locale of locales)
    if (!config.locales.includes(locale))
      throw new Error(`Missing locale in gt.config.json: ${locale}`);
  if (config.defaultLocale !== "en")
    throw new Error("Missing English default locale in gt.config.json");
  const ids = new Map<string, string>();
  for (const row of rows) {
    const [source, ...values] = row;
    if (!source || values.length !== locales.length)
      throw new Error(`Incomplete translation row: ${source}`);
    const id = hash(source, contexts[source]);
    const prior = ids.get(id);
    if (prior !== undefined && prior !== source)
      throw new Error(`Hash collision: ${prior} / ${source}`);
    ids.set(id, source);
    locales.forEach((locale, index) => validateTranslation(source, locale, values[index]!));
  }
  const dir = join(root, "src/i18n/translations");
  const outputs: { path: string; content: string; changed: boolean }[] = [];
  const kept: string[] = [];
  for (const locale of ["en", ...locales]) {
    const path = join(dir, `${locale}.json`);
    const original = readFileSync(path, "utf8");
    const catalog: Record<string, string> = JSON.parse(original);
    for (const row of rows) {
      const source = row[0];
      const id = hash(source, contexts[source]);
      const value = locale === "en" ? source : row[locales.indexOf(locale as Locale) + 1]!;
      if (Object.hasOwn(catalog, id)) {
        if (locale === "en" && catalog[id] !== source)
          throw new Error(`English hash collision: ${source} / ${catalog[id]}`);
        if (catalog[id] !== value) kept.push(`${locale}: ${source} (${id})`);
      } else catalog[id] = value;
    }
    const sorted = Object.fromEntries(
      Object.entries(catalog).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    );
    const content = `${JSON.stringify(sorted, null, 2)}\n`;
    outputs.push({ path, content, changed: content !== original });
  }
  if (!check)
    for (const output of outputs) if (output.changed) writeFileSync(output.path, output.content);
  return { changed: outputs.filter((output) => output.changed).map((output) => output.path), kept };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const result = syncBoardI18n(
      resolve(dirname(fileURLToPath(import.meta.url)), ".."),
      process.argv.includes("--check"),
    );
    for (const item of result.kept) console.log(`Kept existing: ${item}`);
    console.log(result.changed.length ? `Changed: ${result.changed.join(", ")}` : "No changes.");
    if (process.argv.includes("--check") && result.changed.length) process.exitCode = 1;
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
