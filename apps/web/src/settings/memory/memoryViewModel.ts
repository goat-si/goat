// Pure view-model helpers for Settings > Memory and Pen 2 sync status.
// Keeps every user-facing label in plain language (zero internal storage/protocol jargon).
import {
  MEMORY_FOLDERS,
  MEMORY_L1_CAP_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_CAP_BYTES,
  type MemoryFileEntry,
  type MemoryPeerState,
  type MemoryPeerStatus,
  type MemoryStatus,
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
  readonly nodeId: string;
  readonly deviceId: string;
  readonly name: string;
  readonly state: MemoryPeerState;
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

export function fileByteCap(path: string): number {
  return isL1MemoryFile(path) ? MEMORY_L1_CAP_BYTES : MEMORY_PAGE_CAP_BYTES;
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
): {
  readonly bytes: number;
  readonly capBytes: number;
  readonly overByBytes: number;
  readonly overCap: boolean;
  readonly label: string;
  readonly errorText: string | null;
} {
  const bytes = utf8ByteLength(content);
  const capBytes = fileByteCap(path);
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
  return previousBytes >= 200 && nextBytes < previousBytes * 0.5;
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
    if (l1Order.has(norm)) {
      coreFiles.push(file);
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

export function describeIndexState(index: MemoryStatus["index"]): {
  readonly label: string;
  readonly isBuilding: boolean;
  readonly progressPercent: number | null;
} {
  if (index.state === "ready") {
    return { label: "Ready", isBuilding: false, progressPercent: null };
  }
  if (index.state === "missing") {
    return { label: "Needs rebuild", isBuilding: false, progressPercent: null };
  }
  if (index.progress && index.progress.total > 0) {
    const progressPercent = Math.max(
      0,
      Math.min(100, Math.round((index.progress.done / index.progress.total) * 100)),
    );
    return {
      label: `Indexing (${progressPercent}%)`,
      isBuilding: true,
      progressPercent,
    };
  }
  return { label: "Indexing...", isBuilding: true, progressPercent: null };
}

export function deriveStorageMeters(status: MemoryStatus): {
  readonly bars: readonly MemoryStorageBarItem[];
  readonly isBudgetFull: boolean;
  readonly fullBannerText: string | null;
} {
  const filesCap = status.files.budgetBytes;
  const isBudgetFull = filesCap > 0 && status.files.bytes >= filesCap;
  const filesTone: MemoryStorageBarItem["tone"] = isBudgetFull
    ? "full"
    : status.files.bytes > status.files.targetBytes
      ? "warn"
      : "normal";

  const historyPercent = computePercent(status.history.bytes, status.history.capBytes);
  const historyTone: MemoryStorageBarItem["tone"] =
    status.history.capBytes > 0 && status.history.bytes >= status.history.capBytes
      ? "full"
      : historyPercent >= 80
        ? "warn"
        : "normal";

  const indexDesc = describeIndexState(status.index);
  const indexCap = Math.max(status.index.bytes, status.files.budgetBytes, 1);
  const indexTone: MemoryStorageBarItem["tone"] =
    status.index.state === "missing" ? "warn" : "normal";

  const syncCap = status.journal.capBytes;
  const syncPercent = computePercent(status.journal.bytes, syncCap);
  const syncTone: MemoryStorageBarItem["tone"] =
    syncCap > 0 && status.journal.bytes >= syncCap
      ? "full"
      : status.journal.snapshotNeeded ||
          status.journal.bytes > status.journal.targetBytes ||
          syncPercent >= 75
        ? "warn"
        : "normal";

  const fileNoun = status.files.count === 1 ? "file" : "files";
  const rowNoun = status.index.rows === 1 ? "entry" : "entries";
  const pendingSuffix =
    status.journal.pendingOps > 0 ? ` · ${status.journal.pendingOps} pending` : "";
  const indexSuffix = indexDesc.isBuilding
    ? ` · ${indexDesc.label}`
    : status.index.state === "missing"
      ? " · Needs rebuild"
      : "";

  const bars: readonly MemoryStorageBarItem[] = [
    {
      id: "files",
      label: "Memory files",
      usedBytes: status.files.bytes,
      capBytes: filesCap,
      percent: computePercent(status.files.bytes, filesCap),
      tone: filesTone,
      detail: `${formatMemoryBytes(status.files.bytes)} of ${formatMemoryBytes(filesCap)} (${status.files.count} ${fileNoun})`,
    },
    {
      id: "history",
      label: "Change history",
      usedBytes: status.history.bytes,
      capBytes: status.history.capBytes,
      percent: historyPercent,
      tone: historyTone,
      detail: `${formatMemoryBytes(status.history.bytes)} of ${formatMemoryBytes(status.history.capBytes)}`,
    },
    {
      id: "index",
      label: "Search index",
      usedBytes: status.index.bytes,
      capBytes: indexCap,
      percent: computePercent(status.index.bytes, indexCap),
      tone: indexTone,
      detail: `${formatMemoryBytes(status.index.bytes)} · ${status.index.rows} ${rowNoun}${indexSuffix}`,
    },
    {
      id: "sync_queue",
      label: "Sync queue",
      usedBytes: status.journal.bytes,
      capBytes: syncCap,
      percent: syncPercent,
      tone: syncTone,
      detail: `${formatMemoryBytes(status.journal.bytes)} of ${formatMemoryBytes(syncCap)}${pendingSuffix}`,
    },
  ];

  return {
    bars,
    isBudgetFull,
    fullBannerText: isBudgetFull ? MEMORY_FULL_BANNER : null,
  };
}

export function describePeerState(state: MemoryPeerState): {
  readonly label: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (state) {
    case "in_sync":
      return { label: "Up to date", tone: "ok" };
    case "catching_up":
      return { label: "Catching up", tone: "warn" };
    case "offline":
      return { label: "Offline", tone: "muted" };
    case "needs_snapshot":
      return { label: "Needs full refresh", tone: "warn" };
    case "refused":
      return { label: "Sync declined", tone: "danger" };
    case "departed":
      return { label: "Removed", tone: "muted" };
  }
}

function describePeerSyncSummary(peer: MemoryPeerStatus): string {
  const sendCount = Math.max(0, Math.round(peer.behindOps));
  const receiveCount = Math.max(0, Math.round(peer.aheadOps));
  if (sendCount === 0 && receiveCount === 0) {
    return peer.state === "in_sync" ? "All changes synced" : "No pending changes";
  }
  const parts: string[] = [];
  if (sendCount > 0) {
    parts.push(`${sendCount} ${sendCount === 1 ? "change" : "changes"} to send`);
  }
  if (receiveCount > 0) {
    parts.push(`${receiveCount} ${receiveCount === 1 ? "change" : "changes"} to receive`);
  }
  return parts.join(" · ");
}

export function derivePeerRows(
  peers: readonly MemoryPeerStatus[],
  nowMs?: number,
): readonly MemoryPeerDisplay[] {
  return peers.map((peer) => {
    const stateDesc = describePeerState(peer.state);
    const trimmedError = peer.lastError?.trim() ?? "";
    return {
      nodeId: peer.nodeId,
      deviceId: peer.deviceId,
      name: peer.name,
      state: peer.state,
      stateLabel: stateDesc.label,
      tone: stateDesc.tone,
      syncSummary: describePeerSyncSummary(peer),
      lastSyncLabel: formatRelativeMemoryTime(peer.lastSyncAt, nowMs),
      errorText: trimmedError.length > 0 ? trimmedError : null,
    };
  });
}

export function containsForbiddenJargon(text: string): boolean {
  return FORBIDDEN_JARGON_PATTERN.test(text);
}
