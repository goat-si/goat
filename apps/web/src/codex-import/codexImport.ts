// Import from Codex (#7315), the part without React: reads the list of Codex conversations of one machine, keeps what the
// person picked, and imports it in batches. The Codex folder is only read by the host, on the machine that holds it.
import type {
  CodexCatalog, CodexCatalogProject, CodexCatalogThread, CodexImportProblemReason, MachineRef,
} from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";

export type ImportClient = Pick<HostClient, "command">;

/** The most ids one import_codex_threads frame takes. */
export const IMPORT_BATCH = 50;
// The host reads every session file's head for the list, and up to 256 MB for one batch.
const LIST_TIMEOUT_MS = 60_000;
const IMPORT_TIMEOUT_MS = 180_000;

export interface ImportTotals {
  readonly imported: number;
  readonly alreadyPresent: number;
  readonly projectsCreated: number;
  readonly problems: ReadonlyMap<CodexImportProblemReason, number>;
}

export interface ImportState {
  readonly phase: "loading" | "choose" | "importing" | "done" | "failed";
  readonly threads: ReadonlyArray<CodexCatalogThread>;
  readonly projects: ReadonlyMap<string, CodexCatalogProject>;
  readonly catalog: CodexCatalog | null;
  readonly loadingOlder: boolean;
  /** The last "older" page could not be read; the list that is there stays. */
  readonly olderFailed: boolean;
  readonly picked: ReadonlySet<string>;
  readonly showArchived: boolean;
  /** Conversations handled so far and asked for, while importing and after. */
  readonly progress: { readonly done: number; readonly total: number };
  readonly totals: ImportTotals;
  /** Stop was asked for and the running batch has not ended yet. */
  readonly stopping: boolean;
  readonly stopped: boolean;
  /** The host's own words, or null for a failure without any. */
  readonly error: string | null;
}

export interface ImportGroup {
  /** Null: conversations without a project, or whose folder is gone. */
  readonly project: CodexCatalogProject | null;
  readonly threads: ReadonlyArray<CodexCatalogThread>;
}

const NO_TOTALS: ImportTotals = { imported: 0, alreadyPresent: 0, projectsCreated: 0, problems: new Map() };

/** The shown conversations by project, projects by name, those without one last. */
export function importGroups(state: Pick<ImportState, "threads" | "projects" | "showArchived">): ReadonlyArray<ImportGroup> {
  const groups = new Map<string, CodexCatalogThread[]>();
  for (const thread of state.threads) {
    if (thread.archived && !state.showArchived) continue;
    const key = thread.projectKey ?? "";
    const list = groups.get(key);
    if (list) list.push(thread);
    else groups.set(key, [thread]);
  }
  return [...groups]
    .map(([key, threads]) => ({ project: state.projects.get(key) ?? null, threads }))
    .sort((a, b) => (a.project === null ? 1 : 0) - (b.project === null ? 1 : 0)
      || (a.project?.title ?? "").localeCompare(b.project?.title ?? ""));
}

/** The picked conversations that are shown, in list order: hiding archived ones also leaves them out of the import. */
export function pickedIds(state: Pick<ImportState, "threads" | "picked" | "showArchived">): string[] {
  return state.threads.filter((t) => state.picked.has(t.id) && (state.showArchived || !t.archived)).map((t) => t.id);
}

export interface CodexImport {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getState: () => ImportState;
  readonly load: () => Promise<void>;
  readonly loadOlder: () => Promise<void>;
  readonly pick: (ids: ReadonlyArray<string>, on: boolean) => void;
  readonly setShowArchived: (on: boolean) => void;
  readonly run: () => Promise<void>;
  /** Ends the import after the batch that is running. */
  readonly stop: () => void;
}

export function createCodexImport(client: ImportClient, machine: MachineRef | null, newId: () => string = () => crypto.randomUUID()): CodexImport {
  const listeners = new Set<() => void>();
  const target = machine ? { machine } : {};
  let state: ImportState = {
    phase: "loading", threads: [], projects: new Map(), catalog: null, loadingOlder: false, olderFailed: false, picked: new Set(),
    showArchived: false, progress: { done: 0, total: 0 }, totals: NO_TOTALS, stopping: false, stopped: false, error: null,
  };
  const set = (patch: Partial<ImportState>) => {
    state = { ...state, ...patch };
    for (const listener of [...listeners]) listener();
  };
  const send = async (body: Parameters<ImportClient["command"]>[0], key: string, timeoutMs: number): Promise<CommandResult | null> => {
    try {
      return await client.command(body, key, { timeoutMs });
    } catch {
      return null;
    }
  };

  const page = async (before: CodexCatalog["next"]): Promise<CodexCatalog | null> => {
    const answer = await send({ type: "list_codex_threads", ...(before ? { before } : {}), ...target }, newId(), LIST_TIMEOUT_MS);
    if (answer?.ok && answer.value?.codexCatalog) return answer.value.codexCatalog;
    set({ error: answer && !answer.ok ? (answer.error?.message ?? null) : null });
    return null;
  };

  const load = async () => {
    set({ phase: "loading", error: null, olderFailed: false, stopping: false, stopped: false, progress: { done: 0, total: 0 }, totals: NO_TOTALS });
    const catalog = await page(null);
    if (!catalog) return set({ phase: "failed" });
    set({
      phase: "choose", catalog, threads: catalog.threads,
      projects: new Map(catalog.projects.map((p) => [p.key, p])),
      picked: new Set(catalog.threads.filter((t) => !t.archived).map((t) => t.id)),
    });
  };

  const loadOlder = async () => {
    const before = state.catalog?.next;
    if (!before || state.loadingOlder) return;
    set({ loadingOlder: true, olderFailed: false, error: null });
    const catalog = await page(before);
    if (!catalog) return set({ loadingOlder: false, olderFailed: true });
    const known = new Set(state.threads.map((t) => t.id));
    set({
      loadingOlder: false, catalog,
      threads: [...state.threads, ...catalog.threads.filter((t) => !known.has(t.id))],
      projects: new Map([...state.projects, ...catalog.projects.map((p) => [p.key, p] as const)]),
    });
  };

  const run = async () => {
    let queue = pickedIds(state);
    if (state.phase !== "choose" || queue.length === 0) return;
    const total = queue.length;
    const problems = new Map<CodexImportProblemReason, number>();
    let totals: ImportTotals = { ...NO_TOTALS, problems };
    set({ phase: "importing", progress: { done: 0, total }, totals, stopping: false, olderFailed: false, error: null });
    while (queue.length > 0 && !state.stopping) {
      const batch = queue.slice(0, IMPORT_BATCH);
      const body = { type: "import_codex_threads" as const, threadIds: batch, ...target };
      const key = newId();
      let answer = await send(body, key, IMPORT_TIMEOUT_MS);
      // A lost answer: the same key returns the finished batch, and an id that is already here is only counted.
      if (!answer || (!answer.ok && answer.error?.retryable)) answer = await send(body, key, IMPORT_TIMEOUT_MS);
      const report = answer?.ok ? answer.value?.codexImport : undefined;
      if (!report || report.notReached.length >= batch.length) {
        return set({ phase: "failed", stopping: false, error: answer && !answer.ok ? (answer.error?.message ?? null) : null });
      }
      for (const { reason } of report.problems) problems.set(reason, (problems.get(reason) ?? 0) + 1);
      totals = {
        imported: totals.imported + report.imported,
        alreadyPresent: totals.alreadyPresent + report.alreadyPresent,
        projectsCreated: totals.projectsCreated + report.projectsCreated,
        problems: new Map(problems),
      };
      queue = [...report.notReached, ...queue.slice(batch.length)];
      set({ totals, progress: { done: total - queue.length, total } });
    }
    set({ phase: "done", stopping: false, stopped: queue.length > 0 });
  };

  return {
    subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getState: () => state,
    load, loadOlder, run,
    pick: (ids, on) => {
      const picked = new Set(state.picked);
      for (const id of ids) if (on) picked.add(id); else picked.delete(id);
      set({ picked });
    },
    setShowArchived: (showArchived) => set({ showArchived }),
    stop: () => { if (state.phase === "importing") set({ stopping: true }); },
  };
}
