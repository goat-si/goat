// The counts of one machine's artifact library (artifact_facets), by filter: read when a view holds them and again once
// the machine's artifacts changed. ArtifactsFeedController (artifactsFeed.ts) owns the subscription and says when to
// read. Counts no view holds are forgotten.
import type { ArtifactFacetsValue, MachineRef } from "@goat2/contracts-rs";
import { libraryFilterFields, libraryFilterKey, type ArtifactFacetsRequest, type ArtifactLibraryFilter } from "./artifactLibrary.ts";
import type { TimerPort } from "./ports.ts";
import type { CommandResult } from "./wire.ts";

export interface ArtifactFacetsView {
  readonly status: "loading" | "ready" | "unavailable";
  /** The last known counts; they stay while they are read again or cannot be read. */
  readonly facets: ArtifactFacetsValue | null;
  readonly message: string | null;
  /** The reason code the last read failed with. */
  readonly reason?: string | undefined;
}

export const EMPTY_ARTIFACT_FACETS: ArtifactFacetsView = { status: "loading", facets: null, message: null };

/** Changes within this time are counted once; a host that was busy is asked again after it. */
export const ARTIFACT_FACETS_DELAY_MS = 500;
/** Counts one machine is asked for at once: each reads its whole library, and a host refuses more than a few reads. */
const AT_ONCE = 4;

export type ArtifactTimers = Pick<TimerPort, "setTimeout" | "clearTimeout">;

interface HeldFacets {
  readonly filter: ArtifactLibraryFilter;
  readonly watchers: Set<{ readonly changed: () => void }>;
  view: ArtifactFacetsView;
  /** The read whose answer still counts; an answer to any other read is dropped. */
  read: object | null;
  /** The host had no room for the last read: it is asked again shortly. */
  busy: boolean;
}

export class ArtifactFacetHolds {
  private readonly held = new Map<string, HeldFacets>();
  private live = false;
  private timer: ReturnType<TimerPort["setTimeout"]> | null = null;
  /** The machine's artifacts changed since the last count. */
  private outdated = false;
  /** Reads waiting for their turn, and those on their way on this subscription. */
  private waiting: { readonly entry: HeldFacets; readonly read: object }[] = [];
  private running = new Set<object>();
  private readonly machine: MachineRef | null;
  private readonly send: (request: ArtifactFacetsRequest) => Promise<CommandResult>;
  private readonly timers: ArtifactTimers;
  constructor(machine: MachineRef | null, send: (request: ArtifactFacetsRequest) => Promise<CommandResult>, timers: ArtifactTimers) {
    this.machine = machine;
    this.timers = timers;
    this.send = send;
  }

  get size(): number { return this.held.size; }

  view(filter: ArtifactLibraryFilter): ArtifactFacetsView {
    return this.held.get(libraryFilterKey(filter))?.view ?? EMPTY_ARTIFACT_FACETS;
  }

  /** Keeps the filter's counts until the returned release runs; changed runs whenever they did. */
  hold(filter: ArtifactLibraryFilter, changed: () => void): () => void {
    const key = libraryFilterKey(filter);
    let entry = this.held.get(key);
    if (!entry) {
      entry = { filter, watchers: new Set(), view: EMPTY_ARTIFACT_FACETS, read: null, busy: false };
      this.held.set(key, entry);
    }
    const { watchers } = entry;
    const watcher = { changed };
    watchers.add(watcher);
    return () => {
      if (!watchers.delete(watcher) || watchers.size > 0) return;
      this.held.delete(key);
      if (this.held.size === 0) this.clearTimer();
    };
  }

  /** Reads the filter's counts unless they are known or being read. */
  ensure(filter: ArtifactLibraryFilter): void {
    const entry = this.held.get(libraryFilterKey(filter));
    if (entry && this.live && entry.read === null && entry.view.status !== "ready") this.readOne(entry);
  }

  /** A new subscription: what changed before it may have been missed. */
  start(): void {
    this.live = true;
    this.running = new Set();
    this.readAll();
  }

  stop(): void {
    this.live = false;
    this.clearTimer();
    this.waiting = [];
    for (const entry of this.held.values()) entry.read = null;
  }

  unavailable(message: string | null): void {
    this.stop();
    for (const entry of this.held.values()) this.show(entry, { ...entry.view, status: "unavailable", message, reason: undefined });
  }

  onUpdated(): void {
    if (!this.live || this.held.size === 0) return;
    this.outdated = true;
    this.readSoon();
  }

  private readSoon(): void {
    this.timer ??= this.timers.setTimeout(() => {
      this.timer = null;
      // Counts still on their way are waited for: starting over each time would leave the last ones unread for good.
      if (this.outdated && this.waiting.length + this.running.size > 0) return;
      if (this.outdated) this.readAll();
      else for (const entry of this.held.values()) if (entry.read === null && entry.busy) this.readOne(entry);
    }, ARTIFACT_FACETS_DELAY_MS);
  }

  private readAll(): void {
    this.clearTimer();
    this.outdated = false;
    for (const entry of this.held.values()) this.readOne(entry);
  }

  private clearTimer(): void {
    if (this.timer !== null) this.timers.clearTimeout(this.timer);
    this.timer = null;
  }

  private readOne(entry: HeldFacets): void {
    const read = {};
    entry.read = read;
    entry.busy = false;
    if (entry.view.facets === null) this.show(entry, EMPTY_ARTIFACT_FACETS);
    this.waiting.push({ entry, read });
    this.readNext();
  }

  private readNext(): void {
    while (this.running.size < AT_ONCE) {
      const next = this.waiting.shift();
      if (!next) return;
      // Replaced by a newer read, or no view holds it any more.
      if (next.entry.read !== next.read || next.entry.watchers.size === 0) continue;
      const { running } = this;
      running.add(next.read);
      void this.ask(next.entry, next.read).finally(() => {
        running.delete(next.read);
        this.readNext();
        if (this.live && this.outdated && this.waiting.length + this.running.size === 0) this.readSoon();
      });
    }
  }

  private async ask(entry: HeldFacets, read: object): Promise<void> {
    const result = await this.send({ type: "artifact_facets", ...libraryFilterFields(entry.filter), ...(this.machine ? { machine: this.machine } : {}) });
    if (entry.read !== read) return;
    entry.read = null;
    if (!result.ok && result.error?.reason === "busy") {
      entry.busy = true;
      this.readSoon();
      return;
    }
    const facets = result.ok ? (result.value as { readonly artifactFacets?: ArtifactFacetsValue } | undefined)?.artifactFacets : undefined;
    if (facets) this.show(entry, { status: "ready", facets, message: null });
    else this.show(entry, { ...entry.view, status: "unavailable", message: result.error?.message ?? null, reason: result.error?.reason });
  }

  private show(entry: HeldFacets, next: ArtifactFacetsView): void {
    const { view } = entry;
    if (view.status === next.status && view.facets === next.facets && view.message === next.message && view.reason === next.reason) return;
    entry.view = next;
    for (const watcher of entry.watchers) watcher.changed();
  }
}
