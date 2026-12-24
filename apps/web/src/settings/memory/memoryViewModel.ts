// Pure view-model helpers for Settings > Memory and Pen 2 sync status.
// Keeps every user-facing label in plain language (zero internal storage/protocol jargon).
import "../../i18n/groups/settings.ts";
import {
  MEMORY_BOT_L1_MAX_CHARS,
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_HISTORY_GLOBAL_MAX_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_RULES_L1_MAX_CHARS,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  MEMORY_USER_L1_MAX_CHARS,
  readMemoryStatusDetail,
  type MemoryEffectivePromptPreview,
  type MemoryEffectivePromptSlot,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemoryFileKind,
  type MemoryHistoryEntry,
  type MemoryHistoryRun,
  type MemoryIndexState,
  type MemorySemanticStatus,
  type MemoryStatusSnapshot,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
} from "../../host/memory.ts";
import { utf8ByteLength as sharedUtf8ByteLength } from "@goat2/client";
import { getWebLocale, webT, type WebTranslationKey } from "../../i18n/index.ts";
import { stripInlineComments } from "./memoryReaderModel.ts";
import "../../i18n/groups/providerSetup.ts";

const L1_FILE_SET: ReadonlySet<string> = new Set<string>(MEMORY_L1_FILES);
export const FORBIDDEN_JARGON_PATTERN = /\b(?:journal|journals|vector|vectors|hlc|lww)\b/i;

export const MEMORY_FULL_BANNER =
  "Memory is full. Forget items or shorten pages to save more. Forgetting always works.";

export const MEMORY_FORGET_PURGE_PREVIEW =
  "Permanent forget removes matching pages, saved history versions, search index entries, and syncs the removal across your devices.";

export const DREAM_STAGE_ORDER = ["collect", "consolidate", "gate", "commit"] as const;

export type MemoryOverviewScopeFilter = "all" | "shared" | `bot:${string}`;

export interface NewPageFolderOption {
  readonly prefix: string;
  readonly label: string;
  readonly templateTitle: string;
}

export const NEW_PAGE_FOLDER_OPTIONS: readonly NewPageFolderOption[] = [
  { prefix: "projects/", label: "Projects", templateTitle: "Project name" },
  { prefix: "machines/", label: "Machines", templateTitle: "Machine name" },
  { prefix: "companies/", label: "Companies", templateTitle: "Company name" },
  { prefix: "people/", label: "People", templateTitle: "Person name" },
  { prefix: "concepts/", label: "Concepts", templateTitle: "Concept name" },
  { prefix: "sites/", label: "Sites", templateTitle: "Site or service" },
  { prefix: "agent/", label: "Agent", templateTitle: "Working agreement" },
  { prefix: "bots/", label: "Bots", templateTitle: "Bot memory" },
  { prefix: "entities/", label: "Entities", templateTitle: "Entity name" },
  { prefix: "work/", label: "Work", templateTitle: "Work name" },
  { prefix: "playbooks/", label: "Playbooks", templateTitle: "Playbook name" },
  { prefix: "tasks/", label: "Tasks", templateTitle: "Task name" },
];

export interface EpisodicMonthGroup {
  readonly monthKey: string;
  readonly label: string;
  readonly files: readonly MemoryFileEntry[];
}

export interface DiffWordSpan {
  readonly text: string;
  readonly changed: boolean;
}

export interface UnifiedDiffRow {
  readonly kind: "hunk" | "context" | "add" | "remove" | "meta";
  readonly gutter: "@@" | " " | "+" | "-";
  readonly text: string;
  readonly spans: readonly DiffWordSpan[];
}

export interface HistoryRunDayGroup {
  readonly dayKey: string;
  readonly label: string;
  readonly runs: readonly MemoryHistoryRun[];
}

export interface MemoryForgetPurgeTarget {
  readonly path?: string;
  readonly sentence?: string;
  readonly historyVersionCount?: number;
}

export interface MemoryForgetPurgeScope {
  readonly fileCount: number;
  readonly historyVersionCount: number;
  readonly syncedDeviceCount: number;
  readonly totalDeviceCount: number;
  readonly hasGitDir: boolean;
}

export interface MemoryTreeGroup {
  readonly id: string;
  readonly label: string;
  readonly prefix: string | null;
  readonly files: readonly MemoryFileEntry[];
  readonly isConflictGroup: boolean;
}

export interface MarkdownHistoryLine {
  readonly id: string;
  readonly text: string;
}

export interface MemoryStorageBarItem {
  readonly id: "files" | "history" | "index" | "sync_queue";
  readonly label: string;
  readonly usedBytes: number;
  readonly capBytes: number;
  readonly percent: number;
  readonly tone: "normal" | "warn" | "full";
  readonly detail: string;
}

export interface MemoryPeerDisplay {
  readonly key: string;
  readonly nodeId: string | null;
  readonly deviceId: string;
  readonly name: string;
  readonly state: MemorySyncPeerState;
  readonly stateLabel: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
  readonly syncSummary: string;
  readonly lastSyncLabel: string;
  readonly errorText: string | null;
  readonly remoteDisabled: boolean;
}

const MEMORY_GROUPS: readonly { id: string; prefix: string; paths: readonly string[]; label: WebTranslationKey }[] = [
  { id: "people", prefix: "entities/", paths: ["entities/", "people/", "companies/"], label: "settings.memory.v3.people" },
  { id: "projects", prefix: "projects/", paths: ["work/", "projects/"], label: "settings.memory.v3.workProjects" },
  { id: "playbooks", prefix: "playbooks/", paths: ["playbooks/", "agent/"], label: "settings.memory.v3.playbooks" },
  { id: "tasks", prefix: "tasks/", paths: ["tasks/"], label: "settings.memory.v3.tasks" },
  { id: "episodic", prefix: "episodic/", paths: ["episodic/"], label: "settings.memory.v3.journal" },
  { id: "external", prefix: "external/", paths: ["external/"], label: "settings.memory.v3.external" },
  { id: "concepts", prefix: "concepts/", paths: ["concepts/"], label: "settings.memory.tree.group.concepts" },
  { id: "sites", prefix: "sites/", paths: ["sites/"], label: "settings.memory.tree.group.sites" },
  { id: "machines", prefix: "machines/", paths: ["machines/"], label: "settings.memory.tree.group.machines" },
  { id: "bots", prefix: "bots/", paths: ["bots/"], label: "settings.memory.tree.group.bots" },
  { id: "threads", prefix: "threads/", paths: ["threads/"], label: "settings.memory.tree.group.threads" },
  { id: "conflicts", prefix: "conflicts/", paths: ["conflicts/"], label: "settings.memory.tree.group.conflicts" },
];

function normalizePath(path: string): string {
  return path.trim().replace(/^\.\/+/, "").replace(/^\/+/, "");
}

function formatUnit(value: number, unit: string): string {
  if (Math.abs(value - Math.round(value)) < 0.05) {
    return `${Math.round(value)} ${unit}`;
  }
  return `${value.toFixed(1)} ${unit}`;
}

function computePercent(usedBytes: number, capBytes: number): number {
  if (!Number.isFinite(usedBytes) || !Number.isFinite(capBytes) || capBytes <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((usedBytes / capBytes) * 100)));
}

/** The whole UTF-8 length (one argument: a second one never caps it). */
export function utf8ByteLength(text: string): number {
  return sharedUtf8ByteLength(text);
}

export function isL1MemoryFile(path: string): boolean {
  return L1_FILE_SET.has(normalizePath(path));
}

export function fileByteCap(path: string, kind?: MemoryFileKind): number {
  if (kind === "l1" || isL1MemoryFile(path)) return MEMORY_L1_FILE_MAX_BYTES;
  if (kind === "episodic" || normalizePath(path).startsWith("episodic/")) {
    return MEMORY_EPISODIC_SHARD_MAX_BYTES;
  }
  return MEMORY_PAGE_MAX_BYTES;
}

export function formatMemoryBytes(bytes: number): string {
  const safe = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  if (safe < 1024) return `${Math.round(safe)} B`;
  const kb = safe / 1024;
  if (kb < 1024) return formatUnit(kb, "KB");
  const mb = kb / 1024;
  if (mb < 1024) return formatUnit(mb, "MB");
  const gb = mb / 1024;
  return formatUnit(gb, "GB");
}

export function evaluateFileSize(
  path: string,
  content: string,
  kind?: MemoryFileKind,
): {
  readonly bytes: number;
  readonly capBytes: number;
  readonly overByBytes: number;
  readonly overCap: boolean;
  readonly label: string;
  readonly errorText: string | null;
} {
  const bytes = utf8ByteLength(content);
  const capBytes = fileByteCap(path, kind);
  const overByBytes = Math.max(0, bytes - capBytes);
  const overCap = overByBytes > 0;
  return {
    bytes,
    capBytes,
    overByBytes,
    overCap,
    label: `${formatMemoryBytes(bytes)} / ${formatMemoryBytes(capBytes)}`,
    errorText: overCap ? webT("settings.memory.editor.tooLongBy", { size: formatMemoryBytes(overByBytes) }) : null,
  };
}

export function needsShrinkConfirmation(previousContent: string, nextContent: string): boolean {
  const previousBytes = utf8ByteLength(previousContent);
  const nextBytes = utf8ByteLength(nextContent);
  if (previousBytes <= MEMORY_SHRINK_GATE_MIN_BYTES || nextBytes >= previousBytes) {
    return false;
  }
  const dropPercent = Math.floor(((previousBytes - nextBytes) * 100) / previousBytes);
  return dropPercent > MEMORY_SHRINK_GATE_MAX_DROP_PERCENT;
}

export function formatRelativeMemoryTime(
  iso: string | null | undefined,
  nowMs: number = Date.now(),
): string {
  if (!iso) return webT("settings.memory.time.never");
  const parsedMs = Date.parse(iso);
  if (!Number.isFinite(parsedMs)) return webT("settings.memory.time.unknown");
  const diffSec = Math.round((nowMs - parsedMs) / 1000);
  if (diffSec < 45) return webT("settings.memory.time.justNow");
  if (diffSec < 3600) return webT("common.memoryTimeMinutesAgo", { count: Math.max(1, Math.round(diffSec / 60)) });
  if (diffSec < 86_400) return webT("common.memoryTimeHoursAgo", { count: Math.max(1, Math.round(diffSec / 3600)) });
  if (diffSec < 86_400 * 30) return webT("common.memoryTimeDaysAgo", { count: Math.max(1, Math.round(diffSec / 86_400)) });
  return iso.slice(0, 10);
}

export function filterFilesByOverviewScope(
  files: readonly MemoryFileEntry[],
  scopeFilter: MemoryOverviewScopeFilter,
): readonly MemoryFileEntry[] {
  if (scopeFilter === "all") return files;
  if (scopeFilter === "shared") {
    return files.filter((file) => !normalizePath(file.path).startsWith("bots/"));
  }
  const botId = scopeFilter.slice("bot:".length);
  const botPrefix = `bots/${botId}/`;
  return files.filter((file) => normalizePath(file.path).startsWith(botPrefix));
}

export function groupMemoryFiles(
  files: readonly MemoryFileEntry[],
  scopeFilter: MemoryOverviewScopeFilter = "all",
): readonly MemoryTreeGroup[] {
  const scopedFiles = filterFilesByOverviewScope(files, scopeFilter);
  const l1Order = new Map<string, number>(MEMORY_L1_FILES.map((name, index) => [name, index]));
  const coreFiles: MemoryFileEntry[] = [];
  const buckets = new Map(MEMORY_GROUPS.map((group) => [group.id, [] as MemoryFileEntry[]]));
  const otherFiles: MemoryFileEntry[] = [];
  for (const file of scopedFiles) {
    const path = normalizePath(file.path);
    // A bot's private pages stay with the bot regardless of their kind.
    if (!path.startsWith("bots/") && (file.kind === "l1" || l1Order.has(path))) {
      coreFiles.push(file);
      continue;
    }
    const group = path.startsWith("bots/") ? MEMORY_GROUPS.find((item) => item.id === "bots")
      : file.kind === "conflict" ? MEMORY_GROUPS.find((item) => item.id === "conflicts")
      : MEMORY_GROUPS.find((item) => item.paths.some((prefix) => path.startsWith(prefix)));
    if (group) buckets.get(group.id)?.push(file);
    else otherFiles.push(file);
  }
  const groups: MemoryTreeGroup[] = [];
  if (coreFiles.length) {
    coreFiles.sort((a, b) => (l1Order.get(normalizePath(a.path)) ?? 99) - (l1Order.get(normalizePath(b.path)) ?? 99) || a.path.localeCompare(b.path));
    groups.push({ id: "core", label: webT("settings.memory.v3.me"), prefix: null, files: coreFiles, isConflictGroup: false });
  }
  for (const group of MEMORY_GROUPS) {
    const bucket = buckets.get(group.id) ?? [];
    if (!bucket.length && (group.id !== "external" || scopeFilter.startsWith("bot:"))) continue;
    bucket.sort((a, b) => a.path.localeCompare(b.path));
    groups.push({ id: group.id, label: webT(group.label), prefix: group.prefix, files: bucket, isConflictGroup: group.id === "conflicts" });
  }
  if (otherFiles.length) {
    otherFiles.sort((a, b) => a.path.localeCompare(b.path));
    groups.push({ id: "other", label: webT("common.memoryTreeGroupOther"), prefix: null, files: otherFiles, isConflictGroup: false });
  }
  return groups;
}

function extractMarkdownSectionLines(
  content: string,
  headingPattern: RegExp,
  idPrefix: string,
): readonly MarkdownHistoryLine[] {
  const lines = content.split(/\r?\n/);
  const result: MarkdownHistoryLine[] = [];
  let inSection = false;
  for (let index = 0; index < lines.length; index++) {
    const rawLine = lines[index] ?? "";
    const trimmed = rawLine.trim();
    if (headingPattern.test(trimmed)) {
      inSection = true;
      continue;
    }
    if (inSection && /^#{1,2}\s+/.test(trimmed)) {
      inSection = false;
      continue;
    }
    if (!inSection || trimmed.length === 0 || /^<!--.*-->$/.test(trimmed)) continue;
    const bulletMatch = /^\s*(?:[-*+]|\d+\.)\s+(.+)$/.exec(rawLine);
    const extracted = stripInlineComments(bulletMatch?.[1] ?? trimmed);
    if (extracted.length > 0) result.push({ id: `${idPrefix}-${index + 1}`, text: extracted });
  }
  return result;
}

export function extractMarkdownHistoryLines(content: string): readonly MarkdownHistoryLine[] {
  return extractMarkdownSectionLines(content, /^##\s+History\b/i, "history-line");
}

export function extractMarkdownCurrentLines(content: string): readonly MarkdownHistoryLine[] {
  return extractMarkdownSectionLines(content, /^##\s+Current\b/i, "current-line");
}

export function summarizeHistoryEntry(entry: MemoryHistoryEntry): string {
  const lines = entry.content
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const preferred =
    lines.find((line) => !line.startsWith("#")) ?? lines[0] ?? webT("providerSetup.revision", { number: entry.revision });
  const cleaned = preferred.replace(/^(?:[-*+]|\d+\.)\s+/, "").trim();
  return cleaned.length > 0 ? cleaned : webT("providerSetup.revision", { number: entry.revision });
}

export function describeIndexState(
  indexState: MemoryIndexState,
  indexError?: string,
): {
  readonly label: string;
  readonly isBuilding: boolean;
  readonly isError: boolean;
  readonly errorText: string | null;
} {
  switch (indexState) {
    case "ready":
      return { label: webT("settings.memory.index.ready"), isBuilding: false, isError: false, errorText: null };
    case "building":
      return { label: webT("settings.memory.index.indexing"), isBuilding: true, isError: false, errorText: null };
    case "stale":
      return { label: webT("settings.memory.index.needsRefresh"), isBuilding: false, isError: false, errorText: null };
    case "error": {
      const trimmed = indexError?.trim() ?? "";
      return {
        label: webT("settings.memory.index.needsRebuild"),
        isBuilding: false,
        isError: true,
        errorText: trimmed.length > 0 ? trimmed : null,
      };
    }
  }
}

export function deriveStorageMeters(status: MemoryStatusSnapshot): {
  readonly bars: readonly MemoryStorageBarItem[];
  readonly isBudgetFull: boolean;
  readonly fullBannerText: string | null;
} {
  const { budget } = status;
  const filesCap = budget.filesHardBytes;
  const isBudgetFull = budget.overHardCap || (filesCap > 0 && budget.filesBytes >= filesCap);
  const filesTone: MemoryStorageBarItem["tone"] = isBudgetFull
    ? "full"
    : budget.overTarget || budget.filesBytes > budget.filesTargetBytes
      ? "warn"
      : "normal";

  const historyCap = MEMORY_HISTORY_GLOBAL_MAX_BYTES;
  const historyPercent = computePercent(budget.historyBytes, historyCap);
  const historyTone: MemoryStorageBarItem["tone"] =
    historyCap > 0 && budget.historyBytes >= historyCap
      ? "full"
      : historyPercent >= 80
        ? "warn"
        : "normal";

  const indexDesc = describeIndexState(status.indexState, status.indexError);
  const indexCap = Math.max(budget.indexBytes, filesCap, 1);
  const indexTone: MemoryStorageBarItem["tone"] =
    status.indexState === "stale" || status.indexState === "error" ? "warn" : "normal";

  const syncCap = budget.syncJournalHardBytes;
  const syncPercent = computePercent(budget.syncJournalBytes, syncCap);
  const totalPendingOps = status.sync.peers.reduce(
    (sum, peer) => sum + Math.max(0, Math.round(peer.pendingOps)),
    0,
  );
  const syncTone: MemoryStorageBarItem["tone"] =
    syncCap > 0 && budget.syncJournalBytes >= syncCap
      ? "full"
      : status.sync.snapshotNeeded ||
          budget.syncJournalBytes > budget.syncJournalTargetBytes ||
          syncPercent >= 75
        ? "warn"
        : "normal";

  const pendingSuffix = totalPendingOps > 0 ? webT("settings.memory.storage.pendingSuffix", { count: totalPendingOps }) : "";

  const bars: readonly MemoryStorageBarItem[] = [
    {
      id: "files",
      label: webT("settings.memory.storage.files"),
      usedBytes: budget.filesBytes,
      capBytes: filesCap,
      percent: computePercent(budget.filesBytes, filesCap),
      tone: filesTone,
      detail: webT("settings.memory.storage.usedOfCapWithFiles", { used: formatMemoryBytes(budget.filesBytes), cap: formatMemoryBytes(filesCap), count: status.fileCount }),
    },
    {
      id: "history",
      label: webT("settings.memory.storage.history"),
      usedBytes: budget.historyBytes,
      capBytes: historyCap,
      percent: historyPercent,
      tone: historyTone,
      detail: webT("settings.memory.storage.usedOfCap", { used: formatMemoryBytes(budget.historyBytes), cap: formatMemoryBytes(historyCap) }),
    },
    {
      id: "index",
      label: webT("settings.memory.storage.index"),
      usedBytes: budget.indexBytes,
      capBytes: indexCap,
      percent: computePercent(budget.indexBytes, indexCap),
      tone: indexTone,
      detail: `${formatMemoryBytes(budget.indexBytes)} · ${indexDesc.label}`,
    },
    {
      id: "sync_queue",
      label: webT("settings.memory.storage.syncQueue"),
      usedBytes: budget.syncJournalBytes,
      capBytes: syncCap,
      percent: syncPercent,
      tone: syncTone,
      detail: `${webT("settings.memory.storage.usedOfCap", { used: formatMemoryBytes(budget.syncJournalBytes), cap: formatMemoryBytes(syncCap) })}${pendingSuffix}`,
    },
  ];

  return {
    bars,
    isBudgetFull,
    fullBannerText: isBudgetFull ? webT("settings.memory.storage.fullBanner") : null,
  };
}

export function describePeerState(state: MemorySyncPeerState): {
  readonly label: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (state) {
    case "caught_up": return { label: webT("settings.memory.peer.upToDate"), tone: "ok" };
    case "idle": return { label: webT("settings.memory.peer.idle"), tone: "ok" };
    case "connecting": return { label: webT("settings.memory.peer.connecting"), tone: "warn" };
    case "syncing": return { label: webT("settings.memory.peer.syncing"), tone: "warn" };
    case "snapshot_required": return { label: webT("settings.memory.peer.needsFullRefresh"), tone: "warn" };
    case "error": return { label: webT("settings.memory.peer.error"), tone: "danger" };
    case "disabled": return { label: webT("settings.memory.peer.disabled"), tone: "muted" };
  }
}

const REMOTE_MEMORY_SYNC_DISABLED_ERROR = "Remote machine has Memory Sync disabled";

function describePeerSyncSummary(peer: MemorySyncPeerStatus): string {
  const pending = Math.max(0, Math.round(peer.pendingOps));
  if (peer.state === "disabled") {
    return peer.lastError?.trim() === REMOTE_MEMORY_SYNC_DISABLED_ERROR
      ? webT("settings.memory.peer.remoteDisabled")
      : webT("settings.memory.peer.syncDisabled");
  }
  if (peer.snapshotNeeded || peer.state === "snapshot_required") {
    return pending > 0
      ? webT("settings.memory.peer.fullRefreshPending", { count: pending })
      : webT("settings.memory.peer.needsFullRefresh");
  }
  if (pending > 0) {
    return webT("settings.memory.peer.changesPending", { count: pending });
  }
  if (peer.state === "caught_up") return webT("settings.memory.peer.allSynced");
  if (peer.state === "connecting") return webT("settings.memory.peer.connectingDevice");
  if (peer.state === "syncing") return webT("settings.memory.peer.syncingChanges");
  return webT("settings.memory.peer.noPending");
}

export function derivePeerRows(
  peers: readonly MemorySyncPeerStatus[],
  nowMs?: number,
): readonly MemoryPeerDisplay[] {
  return peers.map((peer) => {
    const stateDesc = describePeerState(peer.state);
    const trimmedError = peer.lastError?.trim() ?? "";
    const trimmedName = peer.name?.trim() ?? "";
    const hideDuplicateDisabledError =
      peer.state === "disabled" && trimmedError === REMOTE_MEMORY_SYNC_DISABLED_ERROR;
    return {
      key: peer.nodeId ?? peer.deviceId,
      nodeId: peer.nodeId ?? null,
      deviceId: peer.deviceId,
      name: trimmedName.length > 0 ? trimmedName : peer.deviceId,
      state: peer.state,
      stateLabel: stateDesc.label,
      tone: stateDesc.tone,
      syncSummary: describePeerSyncSummary(peer),
      lastSyncLabel: formatRelativeMemoryTime(peer.lastSyncedAt ?? peer.lastSeenAt, nowMs),
      errorText: !hideDuplicateDisabledError && trimmedError.length > 0 ? trimmedError : null,
      remoteDisabled: hideDuplicateDisabledError,
    };
  });
}

export function containsForbiddenJargon(text: string): boolean {
  return FORBIDDEN_JARGON_PATTERN.test(text);
}

// Month and day labels in the active language ("Dec 2026", "2026년 12월", "Dez. 2026"). UTC so a date key never shifts.
function formatUtcDate(year: number, monthIndex: number, day: number | null): string {
  const options: Intl.DateTimeFormatOptions =
    day === null
      ? { year: "numeric", month: "short", timeZone: "UTC" }
      : { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" };
  return new Intl.DateTimeFormat(getWebLocale(), options).format(new Date(Date.UTC(year, monthIndex, day ?? 1)));
}

export function groupEpisodicByMonth(
  files: readonly MemoryFileEntry[],
): readonly EpisodicMonthGroup[] {
  const buckets = new Map<string, MemoryFileEntry[]>();
  for (const file of files) {
    const norm = normalizePath(file.path);
    if (!norm.startsWith("episodic/")) continue;
    const match = /^episodic\/(\d{4})-(\d{2})(?:-\d{2})?(?:\/|\.|[-_])/.exec(norm);
    const key = match ? `${match[1]}-${match[2]}` : "other";
    const list = buckets.get(key) ?? [];
    list.push(file);
    buckets.set(key, list);
  }
  const keys = [...buckets.keys()].sort((a, b) => {
    if (a === "other") return 1;
    if (b === "other") return -1;
    return b.localeCompare(a);
  });
  return keys.map((monthKey) => {
    const bucket = (buckets.get(monthKey) ?? []).slice().sort((a, b) => b.path.localeCompare(a.path));
    let label = webT("settings.memory.group.otherNotes");
    const parts = /^(\d{4})-(\d{2})$/.exec(monthKey);
    if (parts) {
      const monthIdx = Number(parts[2]) - 1;
      if (monthIdx >= 0 && monthIdx < 12) label = formatUtcDate(Number(parts[1]), monthIdx, null);
    }
    return { monthKey, label, files: bucket };
  });
}

function templateKindForPath(path: string): string {
  const norm = normalizePath(path);
  if (norm.startsWith("projects/")) return "project";
  if (norm.startsWith("machines/")) return "machine";
  if (norm.startsWith("companies/")) return "company";
  if (norm.startsWith("people/")) return "people";
  if (norm.startsWith("concepts/")) return "concept";
  if (norm.startsWith("sites/")) return "site";
  if (norm.startsWith("agent/")) return "agent";
  if (norm.startsWith("bots/") && norm.includes("/routines/")) return "routine";
  if (norm.startsWith("bots/")) return "bot";
  return "concept";
}

export function buildNewPageTemplate(path: string, title: string, nowIso: string): string {
  const cleanTitle = title.trim().length > 0 ? title.trim() : "Untitled page";
  const datePart = /^\d{4}-\d{2}-\d{2}/.test(nowIso) ? nowIso.slice(0, 10) : "2026-12-02";
  return [
    "---",
    `kind: ${templateKindForPath(path)}`,
    `title: ${cleanTitle}`,
    `updated: ${nowIso}`,
    "provenance: user",
    "---",
    "",
    `# ${cleanTitle}`,
    "",
    "## Current",
    "",
    "## History",
    `- [${datePart}] Page created.`,
    "",
  ].join("\n");
}

const NOISY_FRONTMATTER_DIFF_LINE = /^[+-]\s*(?:updated|updated_at)\s*:/i;

export function stripNoisyFrontmatterDiffLines(unifiedDiff: string): {
  readonly filteredDiff: string;
  readonly hiddenLineCount: number;
} {
  if (unifiedDiff.trim().length === 0) return { filteredDiff: "", hiddenLineCount: 0 };
  const lines = unifiedDiff.split(/\r?\n/);
  const headers: string[] = [];
  const hunks: Array<{ readonly header: string; readonly body: string[] }> = [];
  let currentHunk: { readonly header: string; readonly body: string[] } | null = null;
  let hiddenLineCount = 0;

  for (const line of lines) {
    if (line.startsWith("@@")) {
      currentHunk = { header: line, body: [] };
      hunks.push(currentHunk);
      continue;
    }
    if (currentHunk === null) {
      headers.push(line);
      continue;
    }
    if (NOISY_FRONTMATTER_DIFF_LINE.test(line)) {
      hiddenLineCount += 1;
      continue;
    }
    currentHunk.body.push(line);
  }

  const keptHunks = hunks.filter((hunk) =>
    hunk.body.some((line) => (line.startsWith("+") || line.startsWith("-")) && !line.startsWith("+++") && !line.startsWith("---")),
  );
  if (hunks.length > 0 && keptHunks.length === 0) {
    return { filteredDiff: "", hiddenLineCount };
  }
  const out: string[] = [...headers];
  for (const hunk of keptHunks) {
    out.push(hunk.header, ...hunk.body);
  }
  return { filteredDiff: out.join("\n"), hiddenLineCount };
}

function tokenizeWords(text: string): string[] {
  return text.match(/\s+|[\p{L}\p{N}_-]+|[^\s\p{L}\p{N}_-]+/gu) ?? [];
}

function mergeSpans(spans: readonly DiffWordSpan[]): readonly DiffWordSpan[] {
  const merged: DiffWordSpan[] = [];
  for (const span of spans) {
    if (span.text.length === 0) continue;
    const prev = merged[merged.length - 1];
    if (prev && prev.changed === span.changed) {
      merged[merged.length - 1] = { text: prev.text + span.text, changed: prev.changed };
    } else {
      merged.push(span);
    }
  }
  return merged;
}

function diffWordSpans(
  beforeText: string,
  afterText: string,
): { readonly removeSpans: readonly DiffWordSpan[]; readonly addSpans: readonly DiffWordSpan[] } {
  const a = tokenizeWords(beforeText);
  const b = tokenizeWords(afterText);
  if (a.length * b.length > 2500) {
    return {
      removeSpans: [{ text: beforeText, changed: true }],
      addSpans: [{ text: afterText, changed: true }],
    };
  }
  const m = a.length;
  const n = b.length;
  const dp: number[][] = Array.from({ length: m + 1 }, () => new Array<number>(n + 1).fill(0));
  for (let i = m - 1; i >= 0; i--) {
    const row = dp[i];
    const nextRow = dp[i + 1];
    if (!row || !nextRow) continue;
    for (let j = n - 1; j >= 0; j--) {
      row[j] = a[i] === b[j] ? (nextRow[j + 1] ?? 0) + 1 : Math.max(nextRow[j] ?? 0, row[j + 1] ?? 0);
    }
  }
  const removeSpans: DiffWordSpan[] = [];
  const addSpans: DiffWordSpan[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    const tokA = a[i] ?? "";
    const tokB = b[j] ?? "";
    if (tokA === tokB) {
      removeSpans.push({ text: tokA, changed: false });
      addSpans.push({ text: tokB, changed: false });
      i += 1;
      j += 1;
    } else if ((dp[i + 1]?.[j] ?? 0) >= (dp[i]?.[j + 1] ?? 0)) {
      removeSpans.push({ text: tokA, changed: true });
      i += 1;
    } else {
      addSpans.push({ text: tokB, changed: true });
      j += 1;
    }
  }
  while (i < m) removeSpans.push({ text: a[i++] ?? "", changed: true });
  while (j < n) addSpans.push({ text: b[j++] ?? "", changed: true });
  return { removeSpans: mergeSpans(removeSpans), addSpans: mergeSpans(addSpans) };
}

export function parseUnifiedDiff(unifiedDiff: string): readonly UnifiedDiffRow[] {
  if (unifiedDiff.trim().length === 0) return [];
  const lines = unifiedDiff.split(/\r?\n/);
  const rows: UnifiedDiffRow[] = [];
  for (let idx = 0; idx < lines.length; ) {
    const line = lines[idx] ?? "";
    if (line.startsWith("@@")) {
      rows.push({ kind: "hunk", gutter: "@@", text: line, spans: [{ text: line, changed: false }] });
      idx += 1;
    } else if (line.startsWith("--- ") || line.startsWith("+++ ")) {
      rows.push({ kind: "meta", gutter: " ", text: line, spans: [{ text: line, changed: false }] });
      idx += 1;
    } else if (line.startsWith("-")) {
      const removed: string[] = [];
      while (idx < lines.length && (lines[idx] ?? "").startsWith("-") && !(lines[idx] ?? "").startsWith("--- ")) {
        removed.push((lines[idx++] ?? "").slice(1));
      }
      const added: string[] = [];
      while (idx < lines.length && (lines[idx] ?? "").startsWith("+") && !(lines[idx] ?? "").startsWith("+++ ")) {
        added.push((lines[idx++] ?? "").slice(1));
      }
      const pairs = Array.from({ length: Math.min(removed.length, added.length) }, (_, p) =>
        diffWordSpans(removed[p] ?? "", added[p] ?? ""),
      );
      removed.forEach((text, r) =>
        rows.push({ kind: "remove", gutter: "-", text, spans: pairs[r]?.removeSpans ?? [{ text, changed: true }] }),
      );
      added.forEach((text, a) =>
        rows.push({ kind: "add", gutter: "+", text, spans: pairs[a]?.addSpans ?? [{ text, changed: true }] }),
      );
    } else if (line.startsWith("+")) {
      const text = line.slice(1);
      rows.push({ kind: "add", gutter: "+", text, spans: [{ text, changed: true }] });
      idx += 1;
    } else {
      const text = line.startsWith(" ") ? line.slice(1) : line;
      rows.push({ kind: "context", gutter: " ", text, spans: [{ text, changed: false }] });
      idx += 1;
    }
  }
  return rows;
}

function localDayKey(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function formatCalendarDay(dayKey: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dayKey);
  if (!match) return dayKey;
  const month = Number(match[2]);
  const dayNum = Number(match[3]);
  if (month < 1 || month > 12) return dayKey;
  return formatUtcDate(Number(match[1]), month - 1, dayNum);
}

export function groupHistoryRunsByDay(
  runs: readonly MemoryHistoryRun[],
  nowMs: number = Date.now(),
): readonly HistoryRunDayGroup[] {
  const now = new Date(nowMs);
  const todayKey = localDayKey(now);
  // The previous calendar day, not 24 hours ago: a day can be 23 or 25 hours long.
  const yesterdayKey = localDayKey(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1));
  const buckets = new Map<string, MemoryHistoryRun[]>();
  for (const run of runs) {
    const parsedMs = Date.parse(run.at);
    const dayKey = Number.isFinite(parsedMs) ? localDayKey(new Date(parsedMs)) : run.at.slice(0, 10) || "unknown";
    const list = buckets.get(dayKey) ?? [];
    list.push(run);
    buckets.set(dayKey, list);
  }
  const sortedKeys = [...buckets.keys()].sort((a, b) => b.localeCompare(a));
  return sortedKeys.map((dayKey) => {
    const sortedRuns = (buckets.get(dayKey) ?? []).slice().sort((a, b) => b.at.localeCompare(a.at));
    const dateLabel = formatCalendarDay(dayKey);
    const label =
      dayKey === todayKey
        ? webT("settings.memory.history.today", { date: dateLabel })
        : dayKey === yesterdayKey
          ? webT("settings.memory.history.yesterday", { date: dateLabel })
          : dateLabel;
    return { dayKey, label, runs: sortedRuns };
  });
}

export function formatRunFactsSummary(run: MemoryHistoryRun): string {
  let added = 0;
  let moved = 0;
  let removed = 0;
  for (const file of run.files) {
    added += Math.max(0, file.factsAdded);
    moved += Math.max(0, file.factsMovedToHistory);
    removed += Math.max(0, file.factsRemoved);
  }
  if (run.files.length > 0 && (added > 0 || moved > 0 || removed > 0)) {
    return webT("settings.memory.history.factsSummary", { added, moved, removed });
  }
  return run.summary;
}

export function describeSemanticStatus(semantic: MemorySemanticStatus): {
  readonly label: string;
  readonly detail: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
  readonly canDownload: boolean;
  readonly canRebuild: boolean;
} {
  switch (semantic.state) {
    case "ready_warm":
      return { label: webT("settings.memory.semantic.readyWarm"), detail: webT("settings.memory.semantic.inMemory", { size: formatMemoryBytes(semantic.ramBytes) }), tone: "ok", canDownload: false, canRebuild: true };
    case "ready_unloaded":
      return { label: webT("settings.memory.semantic.readyIdle"), detail: webT("settings.memory.semantic.loadsOnDemand"), tone: "ok", canDownload: false, canRebuild: true };
    case "downloading": {
      const pct = Math.max(0, Math.min(100, Math.round(semantic.downloadPercent ?? 0)));
      return { label: webT("settings.memory.semantic.downloading", { percent: pct }), detail: webT("settings.memory.semantic.downloadInProgress"), tone: "warn", canDownload: false, canRebuild: false };
    }
    case "not_downloaded":
      return { label: webT("settings.memory.semantic.notDownloaded"), detail: webT("settings.memory.semantic.downloadForRecall"), tone: "muted", canDownload: true, canRebuild: false };
    case "fallback_fts_only":
      return { label: webT("settings.memory.semantic.keywordOnly"), detail: webT("settings.memory.semantic.keywordDetail"), tone: "warn", canDownload: true, canRebuild: true };
    case "disabled":
      return { label: webT("settings.memory.semantic.disabled"), detail: webT("settings.memory.semantic.disabledDetail"), tone: "muted", canDownload: false, canRebuild: false };
    case "error":
      return { label: webT("settings.memory.semantic.error"), detail: semantic.error?.trim() || webT("settings.memory.semantic.loadError"), tone: "danger", canDownload: true, canRebuild: true };
  }
}

export function buildFallbackEffectivePromptPreview(
  files: readonly MemoryFileEntry[],
  docsByPath: Readonly<Record<string, string | MemoryFileDocument | undefined>>,
  bot?: { readonly botId: string; readonly excludeSharedMemory?: boolean } | null,
): MemoryEffectivePromptPreview {
  const botId = bot?.botId ?? null;
  const excludeSharedMemory = bot?.excludeSharedMemory === true;
  const knownPaths = new Set(files.map((file) => normalizePath(file.path)));
  const slots: MemoryEffectivePromptSlot[] = [];
  const sections: string[] = [];

  const readDocContent = (path: string): string | null => {
    const raw = docsByPath[path];
    if (typeof raw === "string") return raw;
    if (raw && typeof raw.content === "string") return raw.content;
    return knownPaths.has(path) ? "" : null;
  };

  const addSlot = (slot: string, heading: string, path: string, budget: number, excludedReason: string | null) => {
    if (excludedReason !== null) {
      slots.push({ slot, path, charsUsed: 0, charsBudget: budget, truncatedChars: 0, included: false, reason: excludedReason });
      return;
    }
    const content = readDocContent(path)?.trim() ?? null;
    if (content === null || content.length === 0) {
      slots.push({ slot, path, charsUsed: 0, charsBudget: budget, truncatedChars: 0, included: false, reason: "Not loaded or empty" });
      return;
    }
    const truncatedChars = Math.max(0, content.length - budget);
    const used = Math.min(content.length, budget);
    const body = truncatedChars > 0 ? `${content.slice(0, budget)}\n... [truncated: ${truncatedChars} chars]` : content;
    slots.push({ slot, path, charsUsed: used, charsBudget: budget, truncatedChars, included: true });
    sections.push(`## ${heading} (${path} · ${used}/${budget} chars)\n${body}`);
  };

  const excludedMsg = excludeSharedMemory ? "Excluded by bot shared memory isolation" : null;
  addSlot("user", "User Profile", "USER.md", MEMORY_USER_L1_MAX_CHARS, excludedMsg);
  addSlot("global_rules", "Global Operating Rules", "MEMORY.md", MEMORY_RULES_L1_MAX_CHARS, excludedMsg);
  if (botId !== null) addSlot("bot", "Bot Memory", `bots/${botId}/MEMORY.md`, MEMORY_BOT_L1_MAX_CHARS, null);
  slots.push({
    slot: "taxonomy", path: "TAXONOMY.md", charsUsed: 0, charsBudget: 0, truncatedChars: 0,
    included: false, reason: "Filing guide only (never injected on normal turns)",
  });

  const scope = botId ? (excludeSharedMemory ? `bot:${botId}` : `bot:${botId}|shared`) : "shared";
  const body = sections.join("\n\n");
  const rendered = `<goat_memory scope="${scope}" estimate="true">\n${body}\n</goat_memory>`;
  return { ...(botId !== null ? { botId } : {}), excludeSharedMemory, l1Hash: "", slots, rendered };
}

export function estimateForgetPurgeScope(
  target: MemoryForgetPurgeTarget,
  files: readonly MemoryFileEntry[],
  status: MemoryStatusSnapshot | null,
): MemoryForgetPurgeScope {
  const normTargetPath = target.path ? normalizePath(target.path) : null;
  let fileCount = 0;
  if (normTargetPath) {
    const slug = normTargetPath.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
    const conflictPrefix = `conflicts/${slug}/`;
    const matched = files.filter((file) => {
      const p = normalizePath(file.path);
      return p === normTargetPath || p.startsWith(conflictPrefix);
    }).length;
    fileCount = Math.max(1, matched);
  } else if (target.sentence && target.sentence.trim().length > 0) {
    fileCount = files.length > 0 ? 1 : 0;
  }
  const historyVersionCount =
    typeof target.historyVersionCount === "number" && target.historyVersionCount >= 0
      ? Math.round(target.historyVersionCount)
      : fileCount > 0
        ? 1
        : 0;
  const peers = status?.sync.peers ?? [];
  const totalDeviceCount = 1 + peers.length;
  const syncedDeviceCount =
    1 + peers.filter((peer) => peer.state === "caught_up" || peer.state === "idle").length;
  const hasGitDir = status ? readMemoryStatusDetail(status).hasGitDir : false;
  return { fileCount, historyVersionCount, syncedDeviceCount, totalDeviceCount, hasGitDir };
}

/** What a memory tree row shows: a human title when the host knows one, the file name otherwise. */
export interface MemoryFileRowLabel {
  /** Main label: the file's title (project name, thread title, bot name, page title) or file name. */
  readonly primary: string;
  /** Smaller second line: the file name under a title, plus the host's context (date, bot). */
  readonly secondary: string | null;
  /** Hover text: the full logical path, then the first line of the page. */
  readonly tooltip: string;
  /** `true` when {@link primary} is a title rather than the file name. */
  readonly titled: boolean;
}

export function memoryFileRowLabel(file: MemoryFileEntry, fileName: string): MemoryFileRowLabel {
  const title = file.title?.trim() ?? "";
  const subtitle = file.subtitle?.trim() ?? "";
  const summary = file.summary?.trim() ?? "";
  const titled = title.length > 0;
  const secondaryParts: string[] = [];
  if (titled) secondaryParts.push(fileName);
  if (subtitle.length > 0 && !fileName.includes(subtitle) && subtitle !== title) {
    secondaryParts.push(subtitle);
  }
  return {
    primary: titled ? title : fileName,
    secondary: secondaryParts.length > 0 ? secondaryParts.join(" · ") : null,
    tooltip: summary.length > 0 ? `${file.path}\n${summary}` : file.path,
    titled,
  };
}

