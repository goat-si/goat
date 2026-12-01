// Seed fixtures and helpers for FakeMemory scenes (Settings > Memory + Pen 2 sync).
import {
  MEMORY_EPISODIC_SHARD_MAX_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_L1_FILES,
  MEMORY_PAGE_MAX_BYTES,
  type MemoryFileKind,
  type MemoryHistoryEntry,
  type MemorySyncPeerState,
  type MemorySyncPeerStatus,
} from "./memory.ts";

export interface FakeMemoryFile {
  path: string;
  kind: MemoryFileKind;
  content: string;
  revision: string;
  revisionNumber: number;
  updatedAt: string;
  synced: boolean;
  virtualMerged: boolean;
  provenance?: string;
  history: MemoryHistoryEntry[];
}

const UTF8_ENCODER = new TextEncoder();
const L1_SET: ReadonlySet<string> = new Set<string>(MEMORY_L1_FILES);

export function utf8Bytes(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

export function slugifyPath(path: string): string {
  return path.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

export function classifyMemoryFileKind(path: string): MemoryFileKind {
  if (L1_SET.has(path)) return "l1";
  if (path.startsWith("projects/")) return "project";
  if (path.startsWith("concepts/")) return "concept";
  if (path.startsWith("agent/")) return "agent";
  if (path.startsWith("people/")) return "people";
  if (path.startsWith("sites/")) return "site";
  if (path.startsWith("threads/")) return "thread";
  if (path.startsWith("episodic/")) return "episodic";
  if (path.startsWith("conflicts/")) return "conflict";
  return "concept";
}

export function capBytesForKind(kind: MemoryFileKind): number {
  if (kind === "l1") return MEMORY_L1_FILE_MAX_BYTES;
  if (kind === "episodic") return MEMORY_EPISODIC_SHARD_MAX_BYTES;
  return MEMORY_PAGE_MAX_BYTES;
}

export function makeFakeMemoryFile(
  path: string,
  revisionNumber: number,
  updatedAt: string,
  content: string,
  history: MemoryHistoryEntry[],
  opts?: { readonly provenance?: string; readonly synced?: boolean; readonly virtualMerged?: boolean },
): FakeMemoryFile {
  const kind = classifyMemoryFileKind(path);
  return {
    path,
    kind,
    content,
    revision: `rev-${slugifyPath(path)}-${revisionNumber}`,
    revisionNumber,
    updatedAt,
    synced: opts?.synced ?? kind !== "thread",
    virtualMerged: opts?.virtualMerged ?? false,
    ...(opts?.provenance !== undefined ? { provenance: opts.provenance } : {}),
    history,
  };
}

export function seedFakeMemoryFile(
  path: string,
  updatedAt: string,
  actor: string,
  lines: readonly string[],
  historyItems: readonly { readonly at: string; readonly content: string; readonly source?: string }[],
  provenance?: string,
): FakeMemoryFile {
  const slug = slugifyPath(path);
  const fullContent = lines.join("\n");
  const history: MemoryHistoryEntry[] = historyItems.map((item, idx) => {
    const revNum = historyItems.length - idx;
    const prevNum = revNum - 1;
    return {
      revision: `rev-${slug}-${revNum}`,
      ...(prevNum > 0 ? { previousRevision: `rev-${slug}-${prevNum}` } : {}),
      at: item.at,
      actor,
      ...(item.source !== undefined ? { source: item.source } : {}),
      content: item.content,
    };
  });
  return makeFakeMemoryFile(
    path,
    Math.max(1, historyItems.length),
    updatedAt,
    fullContent,
    history,
    provenance !== undefined ? { provenance } : undefined,
  );
}

export function makeFakePeer(
  deviceId: string,
  nodeId: string,
  name: string,
  state: MemorySyncPeerState,
  lastSyncedAt: string | undefined,
  pendingOps: number,
  snapshotNeeded: boolean,
  lastError?: string,
): MemorySyncPeerStatus {
  return {
    deviceId,
    nodeId,
    name,
    state,
    ...(lastSyncedAt !== undefined ? { lastSeenAt: lastSyncedAt, lastSyncedAt } : {}),
    pendingOps,
    snapshotNeeded,
    ...(lastError !== undefined ? { lastError } : {}),
  };
}

export function buildBaseMemoryFiles(): FakeMemoryFile[] {
  return [
    seedFakeMemoryFile(
      "USER.md",
      "2026-12-01T14:00:00Z",
      "ui",
      [
        "# User Preferences",
        "",
        "- Prefers concise, direct summaries with exact file paths.",
        "- Uses TypeScript strict mode and Vitest for unit checks.",
        "- Keeps daily work on MacBook Pro and heavy builds on Mac Studio.",
        "",
        "## History",
        "- 2026-11-28: Added preference for concise status updates.",
        "- 2026-11-30: Noted Mac Studio as the primary build machine.",
      ],
      [
        {
          at: "2026-11-30T18:15:00Z",
          source: "thread:thread-memory-ui#msg-2",
          content: "2026-11-30: Noted Mac Studio as the primary build machine.",
        },
        {
          at: "2026-11-28T11:30:00Z",
          source: "thread:thread-memory-ui#msg-1",
          content: "2026-11-28: Added preference for concise status updates.",
        },
      ],
    ),
    seedFakeMemoryFile(
      "MEMORY.md",
      "2026-12-01T13:50:00Z",
      "ui",
      [
        "# Core Memory",
        "",
        "- Active repository is GOAT 2 desktop and web client.",
        "- Memory pages are plain Markdown synced across signed-in devices.",
        "- Keep core pages under 8 KB so startup stays fast.",
        "",
        "## History",
        "- 2026-11-27: Recorded GOAT 2 monorepo layout.",
        "- 2026-12-01: Added device sync overview notes.",
      ],
      [{ at: "2026-12-01T13:50:00Z", content: "2026-12-01: Added device sync overview notes." }],
    ),
    seedFakeMemoryFile(
      "TAXONOMY.md",
      "2026-11-29T10:00:00Z",
      "ui",
      [
        "# Memory Folder Guide",
        "",
        "- `projects/`: Repository and product notes.",
        "- `concepts/`: Reusable design principles.",
        "- `agent/`: Assistant working agreements.",
        "- `people/`: Collaborators and contact context.",
        "- `sites/`: Workflows for external tools and services.",
        "- `episodic/`: Time-stamped release and meeting notes.",
        "- `threads/`: Summaries linked to past conversations.",
        "",
        "## History",
        "- 2026-11-29: Established default folder taxonomy.",
      ],
      [{ at: "2026-11-29T10:00:00Z", content: "2026-11-29: Established default folder taxonomy." }],
    ),
    seedFakeMemoryFile(
      "projects/goat2.md",
      "2026-12-01T12:30:00Z",
      "agent:codex",
      [
        "# GOAT 2",
        "",
        "- Web client lives in `apps/web` with Vitest and Playwright coverage.",
        "- Quality ratchets block non-null assertions and `any` casts.",
        "",
        "## History",
        "- 2026-12-01: Documented ratchet check command `pnpm check:ratchets`.",
      ],
      [{ at: "2026-12-01T12:30:00Z", content: "2026-12-01: Documented ratchet check command `pnpm check:ratchets`." }],
      "thread:thread-release-checklist",
    ),
    seedFakeMemoryFile(
      "concepts/sync-safety.md",
      "2026-11-30T15:00:00Z",
      "ui",
      [
        "# Safe Multi-Device Sync",
        "",
        "- Concurrent edits preserve both versions by creating a conflict page.",
        "- Forgetting an item always works even when storage is full.",
        "",
        "## History",
        "- 2026-11-30: Captured conflict handling rules.",
      ],
      [{ at: "2026-11-30T15:00:00Z", content: "2026-11-30: Captured conflict handling rules." }],
    ),
    seedFakeMemoryFile(
      "agent/preferences.md",
      "2026-11-28T09:15:00Z",
      "ui",
      [
        "# Agent Collaboration",
        "",
        "- Run targeted tests before handing off changes.",
        "- Keep UI copy in plain everyday language.",
        "",
        "## History",
        "- 2026-11-28: Added plain-language UI reminder.",
      ],
      [{ at: "2026-11-28T09:15:00Z", content: "2026-11-28: Added plain-language UI reminder." }],
    ),
    seedFakeMemoryFile(
      "people/alex.md",
      "2026-11-29T16:40:00Z",
      "ui",
      [
        "# Alex",
        "",
        "- Leads release verification on macOS and Linux.",
        "- Prefers async review notes in pull requests.",
        "",
        "## History",
        "- 2026-11-29: Added Alex's release review focus.",
      ],
      [{ at: "2026-11-29T16:40:00Z", content: "2026-11-29: Added Alex's release review focus." }],
    ),
    seedFakeMemoryFile(
      "sites/github.md",
      "2026-11-26T17:10:00Z",
      "ui",
      [
        "# GitHub Workflow",
        "",
        "- Branch names use `goat2_<lane>` for parallel work.",
        "- Squash-merge is avoided when preserving lane review commits.",
        "",
        "## History",
        "- 2026-11-26: Added branch naming convention.",
      ],
      [{ at: "2026-11-26T17:10:00Z", content: "2026-11-26: Added branch naming convention." }],
    ),
    seedFakeMemoryFile(
      "episodic/2026-11-30-release.md",
      "2026-11-30T20:00:00Z",
      "agent:codex",
      [
        "# 2026-11-30 Release Summary",
        "",
        "- Disk budgets enforced across all build machines.",
        "- All unit and browser tests passed before tagging.",
        "",
        "## History",
        "- 2026-11-30: Logged release summary after verification.",
      ],
      [{ at: "2026-11-30T20:00:00Z", content: "2026-11-30: Logged release summary after verification." }],
    ),
    seedFakeMemoryFile(
      "threads/memory-settings-review.md",
      "2026-12-01T14:05:00Z",
      "ui",
      [
        "# Memory Settings Review",
        "",
        "- Confirmed storage meters use friendly names and clear alerts.",
        "- Checked that search shows a notice while indexing is running.",
        "",
        "## History",
        "- 2026-12-01: Summarized settings UI decisions.",
      ],
      [{ at: "2026-12-01T14:05:00Z", content: "2026-12-01: Summarized settings UI decisions." }],
      "thread:thread-memory-ui",
    ),
  ];
}
