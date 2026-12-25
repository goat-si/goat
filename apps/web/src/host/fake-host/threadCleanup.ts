// The demo host's delete_finished_threads: the rules of crates/goat2-host-ports/src/thread_actions/cleanup.rs over its own threads.
// Folders and failures are what a test or a preset says they are.
import type { ThreadCard, ThreadCleanupFolder, ThreadCleanupItem, ThreadCleanupReason, ThreadCleanupResult } from "@goat2/contracts-rs";
import type { ClientFrame } from "../wire.ts";

export interface FakeCleanupScene {
  /** Work that exists only in a thread's folder, by thread id. */
  readonly folders: Record<string, ThreadCleanupFolder>;
  /** Threads whose delete fails, with the host's words. */
  readonly failures: Record<string, string>;
}

function keepReason(card: ThreadCard, moved: boolean): ThreadCleanupReason | null {
  if (moved) return "moved_elsewhere";
  if (card.kind === "bot") return "bot";
  if (card.needsYou || card.status === "needs_you") return "needs_you";
  if (card.activeRunId || card.status === "running") return "running";
  if (card.status === "queued") return "queued";
  if (card.pinnedAt) return "pinned";
  return card.latestRunCompletedAt ? null : "never_finished";
}

/** Children before their parents. */
function below(root: string, cards: readonly ThreadCard[]): { card: ThreadCard; parent: string; moved: boolean }[] {
  const rows: { card: ThreadCard; parent: string; moved: boolean }[] = [];
  const seen = new Set([root]);
  const walk = (parent: string): void => {
    for (const card of cards) {
      if (card.machine || seen.has(card.id) || (card.parent?.threadId ?? card.launchedBy?.threadId) !== parent) continue;
      seen.add(card.id);
      const moved = !card.parent && card.organizedParentThreadId !== undefined && card.organizedParentThreadId !== parent;
      if (!moved) walk(card.id);
      rows.push({ card, parent, moved });
    }
  };
  walk(root);
  return rows;
}

export function fakeThreadCleanup(
  cards: readonly ThreadCard[], frame: Extract<ClientFrame, { type: "delete_finished_threads" }>, scene: FakeCleanupScene, remove: (threadId: string) => void,
): ThreadCleanupResult {
  const named = frame.threads ? new Map(frame.threads.map((target) => [target.threadId as string, target.seq])) : null;
  const staying = new Set<string>();
  const items: ThreadCleanupItem[] = [];
  for (const { card, parent, moved } of below(frame.threadId, cards)) {
    const folder = scene.folders[card.id];
    const failure = scene.failures[card.id];
    const item = { threadId: card.id, parentThreadId: parent, title: card.title, seq: card.appliedSeq, ...(folder ? { folder } : {}) };
    const reason = keepReason(card, moved) ?? (staying.has(card.id) && (named || !folder) ? "has_kept_child" : null);
    const keep = (why: ThreadCleanupReason) => { staying.add(parent); return { ...item, state: "kept", reason: why } as const; };
    if (named && !named.has(card.id)) { staying.add(parent); continue; }
    if (reason) items.push(keep(reason));
    else if (!named) items.push(folder ? { ...item, state: "unsaved", reason: "unsaved" } : { ...item, state: "deletable" });
    else if (named.get(card.id) !== card.appliedSeq) items.push(keep("changed"));
    else if (folder && !frame.includeUnsaved) items.push(keep("unsaved"));
    else if (failure) {
      staying.add(parent);
      items.push({ ...item, state: "failed", message: failure });
    } else {
      remove(card.id);
      items.push({ ...item, state: "deleted" });
    }
  }
  return { threadId: frame.threadId, items, recoverable: true };
}
