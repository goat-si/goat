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

/** Changes within this time are counted once. */
export const ARTIFACT_FACETS_DELAY_MS = 500;

export type ArtifactTimers = Pick<TimerPort, "setTimeout" | "clearTimeout">;

interface HeldFacets {
  readonly filter: ArtifactLibraryFilter;
  readonly watchers: Set<{ readonly changed: () => void }>;
  view: ArtifactFacetsView;
  /** The read whose answer still counts; an answer to any other read is dropped. */
  read: object | null;
}

export class ArtifactFacetHolds {
  private readonly held = new Map<string, HeldFacets>();
  private live = false;
  private timer: ReturnType<TimerPort["setTimeout"]> | null = null;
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
      entry = { filter, watchers: new Set(), view: EMPTY_ARTIFACT_FACETS, read: null };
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
    if (entry && this.live && entry.read === null && entry.view.status !== "ready") void this.readOne(entry);
  }

  /** A new subscription: what changed before it may have been missed. */
  start(): void {
    this.live = true;
    this.readAll();
  }

  stop(): void {
    this.live = false;
    this.clearTimer();
    for (const entry of this.held.values()) entry.read = null;
  }

  unavailable(message: string | null): void {
    this.stop();
    for (const entry of this.held.values()) this.show(entry, { ...entry.view, status: "unavailable", message, reason: undefined });
  }

  onUpdated(): void {
    if (!this.live || this.held.size === 0 || this.timer !== null) return;
    this.timer = this.timers.setTimeout(() => { this.timer = null; this.readAll(); }, ARTIFACT_FACETS_DELAY_MS);
  }

  private readAll(): void {
    this.clearTimer();
    for (const entry of this.held.values()) void this.readOne(entry);
  }

  private clearTimer(): void {
    if (this.timer !== null) this.timers.clearTimeout(this.timer);
    this.timer = null;
  }

  private async readOne(entry: HeldFacets): Promise<void> {
    const read = {};
    entry.read = read;
    if (entry.view.facets === null) this.show(entry, EMPTY_ARTIFACT_FACETS);
    const result = await this.send({ type: "artifact_facets", ...libraryFilterFields(entry.filter), ...(this.machine ? { machine: this.machine } : {}) });
    if (entry.read !== read) return;
    entry.read = null;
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
