// Pure view-model helpers for Settings > Memory and Pen 2 sync status.
// Keeps every user-facing label in plain language (zero internal storage/protocol jargon).
import {
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_FOLDERS,
  MEMORY_HISTORY_MAX_BYTES_PER_FILE,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_MAX_BYTES,
  MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  type MemoryFileEntry,
  type MemoryFileKind,
  type MemoryHistoryEntry,
  type MemoryIndexState,
  type MemoryStatusSnapshot,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
} from "../../host/memory.ts";

const UTF8_ENCODER = new TextEncoder();
const L1_FILE_SET: ReadonlySet<string> = new Set<string>(MEMORY_L1_FILES);
const FORBIDDEN_JARGON_PATTERN = /\b(?:journal|journals|vector|vectors|hlc|lww)\b/i;

export const MEMORY_FULL_BANNER =
  "Memory is full. Forget items or shorten pages to save more. Forgetting always works.";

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
}

const FOLDER_LABELS: Readonly<Record<(typeof MEMORY_FOLDERS)[number], string>> = {
  "projects/": "Projects",
  "concepts/": "Concepts",
  "agent/": "Agent",
  "people/": "People",
  "sites/": "Sites",
  "episodic/": "Recent notes",
  "threads/": "Threads",
  "conflicts/": "Conflicts",
};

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

export function utf8ByteLength(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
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
    errorText: overCap ? `Too long by ${formatMemoryBytes(overByBytes)}` : null,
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
  if (!iso) return "Never";
  const parsedMs = Date.parse(iso);
  if (!Number.isFinite(parsedMs)) return "Unknown";
  const diffSec = Math.round((nowMs - parsedMs) / 1000);
  if (diffSec < 45) return "Just now";
  if (diffSec < 3600) return `${Math.max(1, Math.round(diffSec / 60))}m ago`;
  if (diffSec < 86_400) return `${Math.max(1, Math.round(diffSec / 3600))}h ago`;
  if (diffSec < 86_400 * 30) return `${Math.max(1, Math.round(diffSec / 86_400))}d ago`;
  return iso.slice(0, 10);
}

export function groupMemoryFiles(
  files: readonly MemoryFileEntry[],
): readonly MemoryTreeGroup[] {
  const l1Order = new Map<string, number>(MEMORY_L1_FILES.map((name, index) => [name, index]));
  const coreFiles: MemoryFileEntry[] = [];
  const folderBuckets = new Map<string, MemoryFileEntry[]>();
  const otherFiles: MemoryFileEntry[] = [];

  for (const folder of MEMORY_FOLDERS) {
    folderBuckets.set(folder, []);
  }

  for (const file of files) {
    const norm = normalizePath(file.path);
    if (file.kind === "l1" || l1Order.has(norm)) {
      coreFiles.push(file);
      continue;
    }
    if (file.kind === "conflict" || norm.startsWith("conflicts/")) {
      folderBuckets.get("conflicts/")?.push(file);
      continue;
    }
    let matched = false;
    for (const folder of MEMORY_FOLDERS) {
      if (norm.startsWith(folder)) {
        folderBuckets.get(folder)?.push(file);
        matched = true;
        break;
      }
    }
    if (!matched) otherFiles.push(file);
  }

  const groups: MemoryTreeGroup[] = [];

  if (coreFiles.length > 0) {
    coreFiles.sort((a, b) => {
      const aRank = l1Order.get(normalizePath(a.path)) ?? 99;
      const bRank = l1Order.get(normalizePath(b.path)) ?? 99;
      return aRank - bRank || a.path.localeCompare(b.path);
    });
    groups.push({
      id: "core",
      label: "Core memory",
      prefix: null,
      files: coreFiles,
      isConflictGroup: false,
    });
  }

  const conflictFiles = folderBuckets.get("conflicts/") ?? [];
  if (conflictFiles.length > 0) {
    conflictFiles.sort((a, b) => a.path.localeCompare(b.path));
    groups.push({
      id: "conflicts",
      label: FOLDER_LABELS["conflicts/"],
      prefix: "conflicts/",
      files: conflictFiles,
      isConflictGroup: true,
    });
  }

  for (const folder of MEMORY_FOLDERS) {
    if (folder === "conflicts/") continue;
    const bucket = folderBuckets.get(folder);
    if (!bucket || bucket.length === 0) continue;
    bucket.sort((a, b) => a.path.localeCompare(b.path));
    groups.push({
      id: folder.slice(0, -1),
      label: FOLDER_LABELS[folder],
      prefix: folder,
      files: bucket,
      isConflictGroup: false,
    });
  }

  if (otherFiles.length > 0) {
    otherFiles.sort((a, b) => a.path.localeCompare(b.path));
    groups.push({
      id: "other",
      label: "Other",
      prefix: null,
      files: otherFiles,
      isConflictGroup: false,
    });
  }

  return groups;
}

export function extractMarkdownHistoryLines(content: string): readonly MarkdownHistoryLine[] {
  const lines = content.split(/\r?\n/);
  const result: MarkdownHistoryLine[] = [];
  let inHistory = false;

  for (let index = 0; index < lines.length; index++) {
    const rawLine = lines[index] ?? "";
    const trimmed = rawLine.trim();
    if (/^##\s+History\b/i.test(trimmed)) {
      inHistory = true;
      continue;
    }
    if (inHistory && /^#{1,2}\s+/.test(trimmed)) {
      inHistory = false;
      continue;
    }
    if (!inHistory || trimmed.length === 0) continue;

    const bulletMatch = /^\s*(?:[-*+]|\d+\.)\s+(.+)$/.exec(rawLine);
    const extracted = bulletMatch?.[1]?.trim() ?? trimmed;
    if (extracted.length > 0) {
      result.push({
        id: `history-line-${index + 1}`,
        text: extracted,
      });
    }
  }

  return result;
}

export function summarizeHistoryEntry(entry: MemoryHistoryEntry): string {
  const lines = entry.content
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const preferred =
    lines.find((line) => !line.startsWith("#")) ?? lines[0] ?? `Revision ${entry.revision}`;
  const cleaned = preferred.replace(/^(?:[-*+]|\d+\.)\s+/, "").trim();
  return cleaned.length > 0 ? cleaned : `Revision ${entry.revision}`;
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
      return { label: "Ready", isBuilding: false, isError: false, errorText: null };
    case "building":
      return { label: "Indexing...", isBuilding: true, isError: false, errorText: null };
    case "stale":
      return { label: "Needs refresh", isBuilding: false, isError: false, errorText: null };
    case "error": {
      const trimmed = indexError?.trim() ?? "";
      return {
        label: "Needs rebuild",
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

  const historyCap = Math.max(status.fileCount, 1) * MEMORY_HISTORY_MAX_BYTES_PER_FILE;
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

  const fileNoun = status.fileCount === 1 ? "file" : "files";
  const pendingSuffix = totalPendingOps > 0 ? ` · ${totalPendingOps} pending` : "";

  const bars: readonly MemoryStorageBarItem[] = [
    {
      id: "files",
      label: "Memory files",
      usedBytes: budget.filesBytes,
      capBytes: filesCap,
      percent: computePercent(budget.filesBytes, filesCap),
      tone: filesTone,
      detail: `${formatMemoryBytes(budget.filesBytes)} of ${formatMemoryBytes(filesCap)} (${status.fileCount} ${fileNoun})`,
    },
    {
      id: "history",
      label: "Change history",
      usedBytes: budget.historyBytes,
      capBytes: historyCap,
      percent: historyPercent,
      tone: historyTone,
      detail: `${formatMemoryBytes(budget.historyBytes)} of ${formatMemoryBytes(historyCap)}`,
    },
    {
      id: "index",
      label: "Search index",
      usedBytes: budget.indexBytes,
      capBytes: indexCap,
      percent: computePercent(budget.indexBytes, indexCap),
      tone: indexTone,
      detail: `${formatMemoryBytes(budget.indexBytes)} · ${indexDesc.label}`,
    },
    {
      id: "sync_queue",
      label: "Sync queue",
      usedBytes: budget.syncJournalBytes,
      capBytes: syncCap,
      percent: syncPercent,
      tone: syncTone,
      detail: `${formatMemoryBytes(budget.syncJournalBytes)} of ${formatMemoryBytes(syncCap)}${pendingSuffix}`,
    },
  ];

  return {
    bars,
    isBudgetFull,
    fullBannerText: isBudgetFull ? MEMORY_FULL_BANNER : null,
  };
}

export function describePeerState(state: MemorySyncPeerState): {
  readonly label: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (state) {
    case "caught_up":
      return { label: "Up to date", tone: "ok" };
    case "idle":
      return { label: "Idle", tone: "ok" };
    case "connecting":
      return { label: "Connecting", tone: "warn" };
    case "syncing":
      return { label: "Syncing", tone: "warn" };
    case "snapshot_required":
      return { label: "Needs full refresh", tone: "warn" };
    case "error":
      return { label: "Sync error", tone: "danger" };
    case "disabled":
      return { label: "Disabled", tone: "muted" };
  }
}

function describePeerSyncSummary(peer: MemorySyncPeerStatus): string {
  const pending = Math.max(0, Math.round(peer.pendingOps));
  if (peer.snapshotNeeded || peer.state === "snapshot_required") {
    return pending > 0
      ? `Needs full refresh · ${pending} ${pending === 1 ? "change" : "changes"} waiting`
      : "Needs full refresh";
  }
  if (pending > 0) {
    return `${pending} ${pending === 1 ? "change" : "changes"} pending`;
  }
  if (peer.state === "caught_up") return "All changes synced";
  if (peer.state === "connecting") return "Connecting to device";
  if (peer.state === "syncing") return "Syncing changes";
  if (peer.state === "disabled") return "Sync disabled";
  return "No pending changes";
}

export function derivePeerRows(
  peers: readonly MemorySyncPeerStatus[],
  nowMs?: number,
): readonly MemoryPeerDisplay[] {
  return peers.map((peer) => {
    const stateDesc = describePeerState(peer.state);
    const trimmedError = peer.lastError?.trim() ?? "";
    const trimmedName = peer.name?.trim() ?? "";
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
      errorText: trimmedError.length > 0 ? trimmedError : null,
    };
  });
}

export function containsForbiddenJargon(text: string): boolean {
  return FORBIDDEN_JARGON_PATTERN.test(text);
}
