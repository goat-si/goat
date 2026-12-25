// "Delete finished threads below" (#7237): reads what is below a thread page by page, keeps the person's choice, and deletes it in
// small requests, children first. The host checks every thread again and answers for each one, so a thread that cannot go never
// takes the others with it, and a request whose answer was lost can be sent again.
import type { MachineRef, ThreadCard, ThreadCleanupItem, ThreadCleanupResult } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { showThreadCleanup } from "./threadCleanupStore.ts";

/** Threads per request: small enough for steady progress, and Stop waits for one request at most. */
const BATCH = 20;
/** Requests in a row that reach no thread before this gives up. */
const IDLE_TRIES = 3;

export type CleanupParent = Pick<ThreadCard, "id" | "title"> & { readonly machine?: MachineRef | null | undefined };

export interface CleanupState {
  readonly phase: "checking" | "ready" | "deleting" | "done" | "failed";
  /** Children before their parents. */
  readonly items: readonly ThreadCleanupItem[];
  readonly recoverable: boolean;
  readonly picked: ReadonlySet<string>;
  /** The threads the person confirmed, by id. */
  readonly confirmed: ReadonlySet<string>;
  readonly reached: number;
  readonly error: string | null;
}

export interface ThreadCleanup {
  readonly parent: CleanupParent;
  readonly subscribe: (listener: () => void) => () => void;
  readonly get: () => CleanupState;
  readonly pick: (ids: readonly string[], on: boolean) => void;
  readonly check: () => Promise<void>;
  readonly start: () => Promise<void>;
  /** Ends after the request under way. */
  readonly stop: () => void;
  readonly close: () => void;
}

const canPick = (item: ThreadCleanupItem, recoverable: boolean): boolean =>
  item.state === "deletable" || (item.state === "unsaved" && recoverable);

/** The threads that go with this choice. One that stays keeps everything above it. */
export function chosenThreads(state: Pick<CleanupState, "items" | "picked" | "recoverable">): ThreadCleanupItem[] {
  const staying = new Set<string>();
  return state.items.filter((item) => {
    const goes = state.picked.has(item.threadId) && canPick(item, state.recoverable) && !staying.has(item.threadId);
    if (!goes) staying.add(item.parentThreadId);
    return goes;
  });
}

/** Threads that could go but for one below them that stays. */
export function heldThreads(state: Pick<CleanupState, "items" | "picked" | "recoverable">): ReadonlySet<string> {
  const goes = new Set<string>(chosenThreads(state).map((item) => item.threadId));
  const staying = new Set(state.items.filter((item) => !goes.has(item.threadId)).map((item) => item.parentThreadId as string));
  return staying;
}

const NOTHING: CleanupState = {
  phase: "checking", items: [], recoverable: true, picked: new Set(), confirmed: new Set(), reached: 0, error: null,
};

export function createThreadCleanup(client: Pick<HostClient, "command">, parent: CleanupParent): ThreadCleanup {
  let state = NOTHING;
  let closed = false;
  let stopping = false;
  const listeners = new Set<() => void>();
  const set = (next: Partial<CleanupState>): void => {
    if (closed) return;
    state = { ...state, ...next };
    for (const listener of [...listeners]) listener();
  };
  const ask = async (more: { cursor?: string; threads?: { threadId: string; seq: number }[]; includeUnsaved?: boolean }): Promise<ThreadCleanupResult | string> => {
    const answer = await client.command({
      type: "delete_finished_threads", threadId: parent.id, ...more, ...(parent.machine ? { machine: parent.machine } : {}),
    } as Parameters<HostClient["command"]>[0]);
    return (answer.ok ? answer.value?.threadCleanup : undefined) ?? answer.error?.message ?? "";
  };

  const check = async (): Promise<void> => {
    set(NOTHING);
    let items: readonly ThreadCleanupItem[] = [];
    let cursor: string | undefined;
    do {
      const page = await ask(cursor === undefined ? {} : { cursor });
      if (closed) return;
      if (typeof page === "string") return set({ phase: "failed", error: page });
      items = [...items, ...page.items];
      cursor = page.nextCursor;
      set({ items, recoverable: page.recoverable });
    } while (cursor !== undefined);
    // Unsaved work is never chosen for the person.
    set({ phase: "ready", picked: new Set(items.filter((item) => item.state === "deletable").map((item) => item.threadId)) });
  };

  const start = async (): Promise<void> => {
    if (state.phase !== "ready") return;
    let left = chosenThreads(state);
    if (left.length === 0) return;
    stopping = false;
    set({ phase: "deleting", confirmed: new Set(left.map((item) => item.threadId)), reached: 0, error: null });
    let idle = 0;
    let error: string | null = null;
    while (left.length > 0 && idle < IDLE_TRIES && !stopping && !closed) {
      // Threads shown as clean never share a request with unsaved ones: a clean one that changed since is then kept.
      const unsaved = left[0]?.state === "unsaved";
      const end = left.findIndex((item) => (item.state === "unsaved") !== unsaved);
      const batch = left.slice(0, Math.min(end < 0 ? left.length : end, BATCH));
      const answer = await ask({ threads: batch.map(({ threadId, seq }) => ({ threadId, seq })), ...(unsaved ? { includeUnsaved: true } : {}) });
      if (typeof answer === "string") {
        // The answer may be lost although the threads are gone: asking again tells.
        error = answer;
        idle += 1;
        continue;
      }
      error = null;
      const told = new Map(answer.items.filter((item) => item.state !== "not_reached").map((item) => [item.threadId as string, item]));
      idle = told.size > 0 ? 0 : idle + 1;
      left = left.filter((item) => !told.has(item.threadId));
      set({ items: state.items.map((item) => told.get(item.threadId) ?? item), reached: state.confirmed.size - left.length });
    }
    set({ phase: "done", error });
  };

  return {
    parent, check, start,
    subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    get: () => state,
    pick: (ids, on) => {
      const picked = new Set(state.picked);
      for (const id of ids) if (on) picked.add(id); else picked.delete(id);
      set({ picked });
    },
    stop: () => { stopping = true; },
    close: () => { closed = true; },
  };
}

export function openThreadCleanup(client: Pick<HostClient, "command">, parent: CleanupParent): void {
  const cleanup = createThreadCleanup(client, parent);
  showThreadCleanup(cleanup);
  void cleanup.check();
}
