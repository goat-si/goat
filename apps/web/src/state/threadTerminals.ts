// P3-T panel move: one registry per thread for its host terminals, shared by the drawer (PersistentThreadTerminals.tsx)
// and the right-panel terminal tabs. It holds what the drawer seam held before (the host's terminal list, terminal_open /
// terminal_close with their in-flight guards, the v1 metadata summaries) so a terminal keeps its session when it moves
// between the two places, and it keeps every listed terminal's host watch mounted while any user is mounted
// (retainTerminalWatch): the viewport that draws a terminal changes on a move, the subscription and its cursor do not.
// The last user's release waits one microtask, so a drawer that unmounts in the same commit as the panel tab that takes
// its terminal (or the reverse) never drops the watches. Listed in docs/PROVENANCE.md (P3-T panel move).
// A host list that was in flight while this client opened or closed a terminal is applied with those changes on top
// (an open the list may predate is added, a close it may predate is removed), so no list result is dropped.
// The host lists every terminal of the thread, finished ones too (crates/goat2-host/src/terminal/service.rs terminal.list
// all: true; terminal_close kills the program and removes the record, while a terminal that finished on its own stays
// listed, live: false, until a person closes it). So: a terminal this client closed is
// dropped from every later list too, the drawer adopts only live terminals it does not already hold
// (adoptDrawerTerminalIds), and a finished terminal keeps its host watch only while a place holds it (keep): a shell that
// exited on its own in the drawer layout or a tab stays readable there, as in v1.
import { useSyncExternalStore } from "react";
import { resolveTerminalSessionLabel } from "@goat2/client/terminal-labels";
import type { HostClient } from "../host/client.ts";
import { recordLastExecutionMachine } from "../lastExecutionMachine.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import type { CommandResult, TerminalSummary } from "../host/wire.ts";
import { initialTerminalGrid, retainTerminalWatch, setTerminalMetadata, terminalCommandValue } from "./terminal";
import { terminalRuntime } from "../terminal/terminalRuntime";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";

/** Where an open or close was asked from: each place shows only its own failures. */
export type TerminalPlace = "drawer" | "panel";

/** queue: wait for an in-flight list or open, then send (a run or hand-off that must not be dropped); otherwise an open
 * asked while one is in flight is dropped (a repeated click on new / split). */
export interface LaunchOptions {
  readonly queue?: boolean;
}

export interface ThreadTerminalsState {
  /** The host's terminals for the thread, null until the first list answers. */
  readonly summaries: ReadonlyArray<TerminalSummary> | null;
  /** Bumps on every host list result (not on this client's own opens and closes). */
  readonly listRevision: number;
  readonly opening: boolean;
  /** The last terminal_list failure (both places show it: both draw from the list). */
  readonly listError: string | null;
  /** The last terminal_open / terminal_close failure, by the place that asked. */
  readonly errors: Readonly<Record<TerminalPlace, string | null>>;
}

const NO_ERRORS: ThreadTerminalsState["errors"] = { drawer: null, panel: null };
const INITIAL: ThreadTerminalsState = { summaries: null, listRevision: 0, opening: false, listError: null, errors: NO_ERRORS };
const message = (failure: unknown) => (failure instanceof Error ? failure.message : String(failure));

export class ThreadTerminals {
  private readonly client: HostClient;
  readonly threadId: string;
  private state: ThreadTerminalsState = INITIAL;
  private readonly listeners = new Set<() => void>();
  private users = 0;
  private generation = 0;
  private listing = false;
  private opening = false;
  private readonly closing = new Set<string>();
  /** This client's opens since the in-flight terminal_list was sent. */
  private readonly openedDuringList = new Map<string, TerminalSummary>();
  /** Terminals this client closed: the host keeps listing them (not live), no list brings them back. Host ids are never
   * reused, so the set is never cleared. */
  private readonly closedHere = new Set<string>();
  /** The terminal ids each place (drawer layout, terminal tab) holds, by owner. */
  private readonly kept = new Map<string, ReadonlyArray<string>>();
  private holdSyncQueued = false;
  private readonly holds = new Map<string, () => void>();
  private stopClient: (() => void) | null = null;
  private stopRemotePanels: (() => void) | null = null;
  private remotePanelsCap: boolean | null = null;
  private deferredRemoteList = false;
  private connected = false;

  constructor(client: HostClient, threadId: string) {
    this.client = client;
    this.threadId = threadId;
  }

  getState = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Subscribes and keeps the registry running for as long. The listener comes first, so it hears what the start reads. */
  hold = (listener: () => void) => {
    const unsubscribe = this.subscribe(listener);
    const release = this.acquire();
    return () => {
      unsubscribe();
      release();
    };
  };

  acquire(): () => void {
    this.users++;
    if (this.users === 1 && this.stopClient === null) this.start();
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.users--;
      if (this.users === 0) queueMicrotask(() => { if (this.users === 0) this.stop(); });
    };
  }

  private start() {
    const generation = ++this.generation;
    this.connected = false;
    this.deferredRemoteList = false;
    this.remotePanelsCap = null;
    const isRemote = threadKeyParts(this.threadId) !== null;
    const watchesCap = isRemote && typeof this.client.watchRemotePanelsCapability === "function";
    const maybeList = () => {
      if (this.client.getSnapshot().connection !== "open") return;
      if (watchesCap && this.remotePanelsCap === null) {
        this.deferredRemoteList = true;
        return;
      }
      this.deferredRemoteList = false;
      this.list(generation);
    };
    if (watchesCap) {
      this.stopRemotePanels = this.client.watchRemotePanelsCapability((enabled) => {
        const prev = this.remotePanelsCap;
        this.remotePanelsCap = enabled;
        if (enabled !== null && this.connected && (this.deferredRemoteList || (prev !== true && enabled === true && this.state.summaries === null))) {
          maybeList();
        }
      });
    }
    const onHost = () => {
      const open = this.client.getSnapshot().connection === "open";
      if (open && !this.connected) maybeList();
      if (!open) {
        this.listing = false;
        this.deferredRemoteList = false;
      }
      this.connected = open;
    };
    const subscribeConn =
      typeof this.client.subscribeConnection === "function" ? this.client.subscribeConnection : this.client.subscribe;
    this.stopClient = subscribeConn(onHost);
    onHost();
  }

  /** True when no view holds this registry and no list/open/close request or kept hold is active. */
  isIdle(): boolean {
    return (
      this.users === 0 &&
      this.listeners.size === 0 &&
      this.stopClient === null &&
      this.kept.size === 0 &&
      !this.listing &&
      !this.opening &&
      this.closing.size === 0
    );
  }

  /** A place (drawer or terminal tab) holds these terminal ids: while it does, a finished one keeps its host watch so the
   * place can draw its last output. Returns the release. A change waits one microtask before it lets a watch go, so a
   * terminal handed from one place to another in one commit keeps its watch. */
  keep(owner: string, terminalIds: ReadonlyArray<string>): () => void {
    this.kept.set(owner, terminalIds);
    this.queueHoldSync();
    return () => {
      if (this.kept.get(owner) !== terminalIds) return;
      this.kept.delete(owner);
      this.queueHoldSync();
    };
  }

  private queueHoldSync() {
    if (this.holdSyncQueued) return;
    this.holdSyncQueued = true;
    queueMicrotask(() => {
      this.holdSyncQueued = false;
      if (this.stopClient !== null && this.state.summaries) this.syncHolds(this.state.summaries);
    });
  }

  /** One host watch per listed terminal that is live or that a place holds. */
  private syncHolds(summaries: ReadonlyArray<TerminalSummary>) {
    const held = new Set([...this.kept.values()].flat());
    const wanted = new Set(summaries.filter(({ terminalId, live }) => live || held.has(terminalId)).map(({ terminalId }) => terminalId));
    for (const [terminalId, release] of this.holds) {
      if (wanted.has(terminalId)) continue;
      release();
      this.holds.delete(terminalId);
    }
    for (const terminalId of wanted) {
      if (!this.holds.has(terminalId)) this.holds.set(terminalId, retainTerminalWatch(this.threadId, terminalId));
    }
  }

  private stop() {
    this.generation++;
    this.stopClient?.();
    this.stopClient = null;
    this.stopRemotePanels?.();
    this.stopRemotePanels = null;
    this.remotePanelsCap = null;
    this.deferredRemoteList = false;
    this.listing = false;
    this.openedDuringList.clear();
    for (const release of this.holds.values()) release();
    this.holds.clear();
    setTerminalMetadata(this.client, this.threadId, null);
    this.state = INITIAL;
    this.emit();
  }

  private emit() {
    for (const listener of this.listeners) listener();
  }

  private update(change: Partial<ThreadTerminalsState>) {
    this.state = { ...this.state, ...change };
    this.emit();
  }

  private setError(place: TerminalPlace, error: string | null) {
    if (this.state.errors[place] !== error) this.update({ errors: { ...this.state.errors, [place]: error } });
  }

  /** A failure that happened after the terminal opened (P3-T project scripts: the script's input was refused). */
  reportError(place: TerminalPlace, error: string) {
    this.setError(place, error);
  }

  /** P3-T project scripts: resolves true once the host's list for this thread is in and no list or terminal_open is in
   * flight (launch opens one terminal at a time), false once the list failed or the host is not connected (a run then
   * reports the failure instead of waiting). */
  ready(): Promise<boolean> {
    const settled = (): boolean | null => {
      if (this.client.getSnapshot().connection !== "open") return false;
      if (this.listing || this.opening) return null;
      if (this.state.listError !== null) return false;
      return this.state.summaries !== null ? true : null;
    };
    const now = settled();
    if (now !== null) return Promise.resolve(now);
    return new Promise((resolve) => {
      const stop = this.subscribe(() => {
        const next = settled();
        if (next === null) return;
        stop();
        resolve(next);
      });
    });
  }

  private replace(next: ReadonlyArray<TerminalSummary>, fromList: boolean) {
    setTerminalMetadata(this.client, this.threadId, next);
    this.syncHolds(next);
    this.update(fromList
      ? { summaries: next, listRevision: this.state.listRevision + 1, listError: null }
      : { summaries: next });
  }

  private list(generation: number) {
    if (this.listing) return;
    this.listing = true;
    this.openedDuringList.clear();
    void this.client.terminalList(this.threadId).then((result) => {
      if (generation !== this.generation) return;
      this.listing = false;
      const terminals = terminalCommandValue(result)?.terminals;
      if (!terminals) throw new Error("The host returned no terminal list.");
      const listed = new Set(terminals.map(({ terminalId }) => terminalId));
      const next = [
        ...terminals.filter(({ terminalId }) => !this.closedHere.has(terminalId)),
        ...[...this.openedDuringList.values()].filter(({ terminalId }) => !listed.has(terminalId)),
      ];
      this.openedDuringList.clear();
      this.replace(next, true);
    }).catch((failure: unknown) => {
      if (generation !== this.generation) return;
      this.listing = false;
      this.openedDuringList.clear();
      this.update({ listError: message(failure) });
    });
  }

  /** terminal_open in cwd, asked from place; placeTerminal puts the new terminal where it belongs (drawer layout or a
   * panel tab). A release and re-acquire while the open is pending restarts the list: the terminal joins that list.
   * Returns the opened terminal, or null when it did not open (busy, not connected, or refused: then place's error). */
  async launch(
    cwd: string | null,
    place: TerminalPlace,
    placeTerminal: (terminal: TerminalSummary) => void,
    grid: { cols: number; rows: number } = initialTerminalGrid,
    options: LaunchOptions = {},
  ): Promise<TerminalSummary | null> {
    // A null folder lets the host open in the thread's own folder (terminal_open without cwd): a just-started chat.
    return this.openWith(place, placeTerminal, () => this.client.terminalOpen({ threadId: this.threadId, ...(cwd === null ? {} : { cwd }), ...grid }), options);
  }

  /** P3-T TUI hand-off: terminal_open_tui for the thread's native session, placed and reported like launch (one open at a
   * time, queued behind an in-flight list or open; the host's refusal becomes place's error). The TUI terminal is an
   * ordinary terminal of the thread. A grid function is read when the frame is sent (after any wait), so it measures the
   * drawer as it is then. */
  async launchTui(
    place: TerminalPlace,
    placeTerminal: (terminal: TerminalSummary) => void,
    grid: { cols: number; rows: number } | (() => { cols: number; rows: number }) = initialTerminalGrid,
  ): Promise<TerminalSummary | null> {
    const sized = () => (typeof grid === "function" ? grid() : grid);
    return this.openWith(place, placeTerminal, () => this.client.terminalOpenTui({ threadId: this.threadId, ...sized() }), { queue: true });
  }

  private async openWith(
    place: TerminalPlace,
    placeTerminal: (terminal: TerminalSummary) => void,
    request: () => Promise<CommandResult>,
    options: LaunchOptions,
  ): Promise<TerminalSummary | null> {
    // ready() resolves on a later microtask: another open may have started by then, so check again and send in the same
    // turn as the check (several queued opens then go one at a time, none dropped).
    while (options.queue && (this.listing || this.opening || !this.state.summaries)) {
      if (!(await this.ready())) return null;
    }
    if (!this.state.summaries || this.listing || this.opening || this.client.getSnapshot().connection !== "open") return null;
    this.opening = true;
    this.update({ opening: true });
    this.setError(place, null);
    try {
      const terminal = terminalCommandValue(await request())?.terminal;
      if (!terminal) throw new Error("The host returned no terminal.");
      recordLastExecutionMachine(threadKeyParts(this.threadId)?.nodeId ?? null);
      if (this.users > 0) this.added(terminal);
      placeTerminal(terminal);
      return terminal;
    } catch (failure) {
      this.setError(place, message(failure));
      return null;
    } finally {
      this.opening = false;
      this.update({ opening: false });
    }
  }

  private added(terminal: TerminalSummary) {
    if (this.listing) this.openedDuringList.set(terminal.terminalId, terminal);
    const current = this.state.summaries;
    if (current && !current.some(({ terminalId }) => terminalId === terminal.terminalId)) this.replace([...current, terminal], false);
  }

  /** terminal_close, asked from place; closed runs once the host has closed it (the lifted viewport may also report its
   * exit later), failed once the host refused it (the failure is then place's error). */
  async close(terminalId: string, place: TerminalPlace, closed: () => void, failed?: () => void): Promise<void> {
    if (this.closing.has(terminalId) || !this.state.summaries?.some((entry) => entry.terminalId === terminalId)) return;
    this.closing.add(terminalId);
    this.setError(place, null);
    let refused = false;
    try {
      terminalCommandValue(await this.client.terminalClose(terminalId, { threadId: this.threadId }));
      this.closedHere.add(terminalId);
      terminalRuntime.forget(this.threadId, terminalId);
      this.openedDuringList.delete(terminalId);
      const current = this.state.summaries;
      if (current) this.replace(current.filter((entry) => entry.terminalId !== terminalId), false);
      closed();
    } catch (failure) {
      this.setError(place, message(failure));
      refused = true;
    } finally {
      this.closing.delete(terminalId);
    }
    if (refused) failed?.();
  }

  /** v1 useThreadTerminalActions closeTerminalSession's fallback after a failed close: type exit into the terminal. */
  async typeExit(terminalId: string): Promise<void> {
    await this.client.writeTerminal(terminalId, "exit\n", { threadId: this.threadId });
  }
}

/** Each listed terminal's label, as v1 names its terminal tabs and drawer rows (ChatView.tsx:902-910). */
export function terminalLabelsOf(summaries: ReadonlyArray<TerminalSummary> | null): Map<string, string> {
  return new Map(summaries?.map((summary) => [
    summary.terminalId, resolveTerminalSessionLabel(summary.terminalId, { label: summary.title }),
  ]));
}

/** The drawer's terminal ids after a host list (v1 PersistentThreadTerminals reconcile): the saved layout's ids the host
 * still lists, in their order, then the live terminals the drawer does not hold yet. Ids a panel tab holds are the tab's
 * (v1 drawerTerminalSessions). A finished terminal is never adopted (the person closed it, or it ended while no place
 * held it); one already in the layout stays, readable. */
export function adoptDrawerTerminalIds(
  existing: ReadonlyArray<string>,
  listed: ReadonlyArray<TerminalSummary>,
  panelIds: ReadonlySet<string>,
): string[] {
  const held = new Set(existing);
  const served = listed.filter(({ terminalId }) => !panelIds.has(terminalId));
  const servedIds = new Set(served.map(({ terminalId }) => terminalId));
  return [
    ...existing.filter((id) => servedIds.has(id)),
    ...served.filter(({ terminalId, live }) => live && !held.has(terminalId)).map(({ terminalId }) => terminalId),
  ];
}

export const MAX_IDLE_THREAD_TERMINAL_REGISTRIES = 64;
const registries = new WeakMap<HostClient, Map<string, ThreadTerminals>>();
const activeRegistryMaps = new Set<WeakRef<Map<string, ThreadTerminals>>>();

function pruneIdleRegistries(byThread: Map<string, ThreadTerminals>, maxIdle: number): number {
  let idleCount = 0;
  for (const entry of byThread.values()) {
    if (entry.isIdle()) idleCount += 1;
  }
  if (idleCount <= maxIdle) return 0;
  let evicted = 0;
  let toDrop = idleCount - maxIdle;
  for (const [key, entry] of byThread) {
    if (toDrop <= 0) break;
    if (!entry.isIdle()) continue;
    byThread.delete(key);
    evicted += 1;
    toDrop -= 1;
  }
  return evicted;
}

registerIdleReclaimer((pass) => {
  const keep = pass.reason === "memory-watchdog" ? 0 : 16;
  for (const ref of [...activeRegistryMaps]) {
    const map = ref.deref();
    if (!map) {
      activeRegistryMaps.delete(ref);
      continue;
    }
    pruneIdleRegistries(map, keep);
  }
});

export function threadTerminals(client: HostClient, threadId: string): ThreadTerminals {
  let byThread = registries.get(client);
  if (!byThread) {
    byThread = new Map<string, ThreadTerminals>();
    registries.set(client, byThread);
    activeRegistryMaps.add(new WeakRef(byThread));
  }
  const existing = byThread.get(threadId);
  if (existing) {
    byThread.delete(threadId);
    byThread.set(threadId, existing);
    return existing;
  }
  const created = new ThreadTerminals(client, threadId);
  byThread.set(threadId, created);
  if (byThread.size > MAX_IDLE_THREAD_TERMINAL_REGISTRIES) {
    pruneIdleRegistries(byThread, MAX_IDLE_THREAD_TERMINAL_REGISTRIES);
  }
  return created;
}

/** Uses the thread's terminal registry while mounted (no host or no thread: none). */
export function useThreadTerminals(client: HostClient | null, threadId: string | null) {
  const registry = client === null || threadId === null ? null : threadTerminals(client, threadId);
  const state = useSyncExternalStore(registry?.hold ?? noSubscribe, registry?.getState ?? initialState);
  return { registry, state };
}

const noSubscribe = () => () => {};
const initialState = () => INITIAL;
