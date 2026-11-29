// P3-T panel move: one registry per thread for its host terminals, shared by the drawer (PersistentThreadTerminals.tsx)
// and the right-panel terminal tabs. It holds what the drawer seam held before (the host's terminal list, terminal_open /
// terminal_close with their in-flight guards, the v1 metadata summaries) so a terminal keeps its session when it moves
// between the two places, and it keeps every listed terminal's host watch mounted while any user is mounted
// (retainTerminalWatch): the viewport that draws a terminal changes on a move, the subscription and its cursor do not.
// The last user's release waits one microtask, so a drawer that unmounts in the same commit as the panel tab that takes
// its terminal (or the reverse) never drops the watches. Listed in docs/PROVENANCE.md (P3-T panel move).
import { useLayoutEffect, useSyncExternalStore } from "react";
import type { HostClient } from "../../../host/client.ts";
import type { TerminalSummary } from "../../../host/wire.ts";
import { initialTerminalGrid, retainTerminalWatch, setTerminalMetadata, terminalCommandValue } from "./terminal";

export interface ThreadTerminalsState {
  /** The host's terminals for the thread, null until the first list answers. */
  readonly summaries: ReadonlyArray<TerminalSummary> | null;
  /** Bumps on every host list result (not on this client's own opens and closes). */
  readonly listRevision: number;
  readonly opening: boolean;
  readonly error: string | null;
}

const INITIAL: ThreadTerminalsState = { summaries: null, listRevision: 0, opening: false, error: null };
const message = (failure: unknown) => (failure instanceof Error ? failure.message : String(failure));

export class ThreadTerminals {
  private state: ThreadTerminalsState = INITIAL;
  private readonly listeners = new Set<() => void>();
  private users = 0;
  private generation = 0;
  private revision = 0;
  private listing = false;
  private opening = false;
  private readonly closing = new Set<string>();
  private readonly holds = new Map<string, () => void>();
  private stopClient: (() => void) | null = null;
  private connected = false;

  constructor(private readonly client: HostClient, readonly threadId: string) {}

  getState = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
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
    const onHost = () => {
      const open = this.client.getSnapshot().connection === "open";
      if (open && !this.connected) this.list(generation);
      if (!open) this.listing = false;
      this.connected = open;
    };
    this.stopClient = this.client.subscribe(onHost);
    onHost();
  }

  private stop() {
    this.generation++;
    this.stopClient?.();
    this.stopClient = null;
    this.listing = false;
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

  private replace(next: ReadonlyArray<TerminalSummary>, fromList: boolean) {
    this.revision++;
    setTerminalMetadata(this.client, this.threadId, next);
    const ids = new Set(next.map(({ terminalId }) => terminalId));
    for (const [terminalId, release] of this.holds) {
      if (ids.has(terminalId)) continue;
      release();
      this.holds.delete(terminalId);
    }
    for (const terminalId of ids) {
      if (!this.holds.has(terminalId)) this.holds.set(terminalId, retainTerminalWatch(this.threadId, terminalId));
    }
    this.update(fromList
      ? { summaries: next, listRevision: this.state.listRevision + 1, error: null }
      : { summaries: next });
  }

  private list(generation: number) {
    if (this.listing) return;
    this.listing = true;
    const listedAtRevision = this.revision;
    void this.client.terminalList(this.threadId).then((result) => {
      if (generation !== this.generation) return;
      this.listing = false;
      const terminals = terminalCommandValue(result)?.terminals;
      if (!terminals) throw new Error("The host returned no terminal list.");
      if (this.revision === listedAtRevision) this.replace(terminals, true);
    }).catch((failure: unknown) => {
      if (generation !== this.generation) return;
      this.listing = false;
      this.update({ error: message(failure) });
    });
  }

  /** terminal_open in cwd; place puts the new terminal where it belongs (drawer layout or a panel tab). */
  async launch(cwd: string, place: (terminal: TerminalSummary) => void): Promise<void> {
    if (!this.state.summaries || this.listing || this.opening || this.client.getSnapshot().connection !== "open") return;
    this.opening = true;
    this.update({ opening: true, error: null });
    try {
      const terminal = terminalCommandValue(await this.client.terminalOpen({ threadId: this.threadId, cwd, ...initialTerminalGrid }))?.terminal;
      if (!terminal) throw new Error("The host returned no terminal.");
      if (this.users > 0) this.replace([...(this.state.summaries ?? []), terminal], false);
      place(terminal);
    } catch (failure) {
      this.update({ error: message(failure) });
    } finally {
      this.opening = false;
      this.update({ opening: false });
    }
  }

  /** terminal_close; closed runs once the host has closed it (the lifted viewport may also report its exit later). */
  async close(terminalId: string, closed: () => void): Promise<void> {
    if (this.closing.has(terminalId) || !this.state.summaries?.some((entry) => entry.terminalId === terminalId)) return;
    this.closing.add(terminalId);
    this.update({ error: null });
    try {
      terminalCommandValue(await this.client.terminalClose(terminalId));
      this.replace(this.state.summaries?.filter((entry) => entry.terminalId !== terminalId) ?? [], false);
      closed();
    } catch (failure) {
      this.update({ error: message(failure) });
    } finally {
      this.closing.delete(terminalId);
    }
  }
}

const registries = new WeakMap<HostClient, Map<string, ThreadTerminals>>();

export function threadTerminals(client: HostClient, threadId: string): ThreadTerminals {
  const byThread = registries.get(client) ?? new Map<string, ThreadTerminals>();
  registries.set(client, byThread);
  const existing = byThread.get(threadId);
  if (existing) return existing;
  const created = new ThreadTerminals(client, threadId);
  byThread.set(threadId, created);
  return created;
}

/** Uses the thread's terminal registry while mounted (no host or no thread: none). */
export function useThreadTerminals(client: HostClient | null, threadId: string | null) {
  const registry = client === null || threadId === null ? null : threadTerminals(client, threadId);
  useLayoutEffect(() => registry?.acquire(), [registry]);
  const state = useSyncExternalStore(registry?.subscribe ?? noSubscribe, registry?.getState ?? initialState);
  return { registry, state };
}

const noSubscribe = () => () => {};
const initialState = () => INITIAL;
