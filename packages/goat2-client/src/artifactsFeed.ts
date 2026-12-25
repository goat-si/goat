// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the shell's view of durable artifacts. One subscribe_artifacts
// per machine scope (this machine, or another machine through the connected host when it says remoteArtifacts), opened
// while some view uses that scope and renewed on reconnect. The list is read once per subscription (artifact_list pages)
// and kept current from artifact_updated (metadata only). An artifacts_resync error means the feed fell behind: the
// scope lists and subscribes again. Nothing is sent before host_status says the host has the store (artifacts/1).
//
// A view that shows one artifact holds that record instead of the machine's list (useRecord, artifactRecordHolds.ts):
// the same subscription, one artifact_get and no artifact_list.
// A view that shows one thread's artifacts holds a window on them (useWindow, artifactWindow.ts): the same subscription,
// and one filtered artifact_list or artifact_query per page it asks for.
// A view that shows the library's counts holds them (useFacets, artifactFacets.ts), read with artifact_facets.
//
// Platform-neutral core (Part 3 slice 5A): Web and Mobile hand it a send callback, a sub-id source, a host-status source
// and a read command; it touches no DOM, React, Electron or React Native API.
import type { ArtifactRecord, ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { ArtifactFacetHolds, EMPTY_ARTIFACT_FACETS, type ArtifactFacetsView, type ArtifactTimers } from "./artifactFacets.ts";
import type { ArtifactFacetsRequest, ArtifactLibraryFilter } from "./artifactLibrary.ts";
import { ArtifactRecordHolds, EMPTY_ARTIFACT_RECORD, sameRecord, type ArtifactGetRequest, type ArtifactRecordView } from "./artifactRecordHolds.ts";
import { ARTIFACT_LIST_PAGE, ArtifactWindows, EMPTY_ARTIFACT_WINDOW, artifactListPage, newestFirst, type ArtifactPageRequest, type ArtifactPageSource, type ArtifactWindowView } from "./artifactWindow.ts";
import { extractRemoteHostCapabilities, type HostStatusFrame } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";

/** Why a host-status source called back: a fresh status, the subscription's error, or a reset (reconnect). */
export type HostStatusFeedEvent = "status" | "error" | "reset";

/** The host_status feed a controller follows (Web: HostStatusFeed); replays the latest status on watch. */
export interface HostStatusFeedSource {
  watch(cb: (status: HostStatusFrame | null, event: HostStatusFeedEvent) => void): () => void;
}

export type { ArtifactListRequest } from "./artifactWindow.ts";

export type ArtifactsScopeStatus = "loading" | "ready" | "unavailable";

export interface ArtifactsScopeList {
  readonly status: ArtifactsScopeStatus;
  /** Newest first (createdAtMs, then id), as artifact_list orders them. */
  readonly artifacts: readonly ArtifactRecord[];
  /** Identities deleted while this scope has been live, for open viewers. */
  readonly deletedArtifactIds: readonly string[];
  /** Why the scope is unavailable (the host's or the machine's reason). */
  readonly message: string | null;
  readonly machine: MachineRef | null;
}

export interface ArtifactsFeed {
  /** host_status has answered. */
  readonly known: boolean;
  /** host_status.artifacts: this host's store is open. */
  readonly available: boolean;
  /** host_status.remoteArtifacts: this host forwards artifact frames to other machines. */
  readonly remote: boolean;
  /** host_status.artifactLibrary: this host answers artifact_query and artifact_facets. */
  readonly library: boolean;
  /** host_status.remoteArtifactLibrary: this host forwards them to other machines. */
  readonly remoteLibrary: boolean;
  /** host_status.artifactShares: this window may share artifacts of its own machine by link. */
  readonly shares: boolean;
  /** host_status.artifactAi: this host takes the ai bridge in artifact_render_open. */
  readonly ai: boolean;
  /** Machines (artifactsScopeKey) that answered that they are too old for the library. */
  readonly outdated: readonly string[];
  /** The machines some view lists; one with only records, windows or counts held is not among them. */
  readonly scopes: Readonly<Record<string, ArtifactsScopeList>>;
}

export const EMPTY_ARTIFACTS_FEED: ArtifactsFeed = { known: false, available: false, remote: false, library: false, remoteLibrary: false, shares: false, ai: false, outdated: [], scopes: {} };
/** A scope reads at most this many pages of 100; older artifacts stay reachable from their thread. */
const MAX_PAGES = 20;

/** "local" for this machine, else the machine's node id. */
export function artifactsScopeKey(machine: MachineRef | null | undefined): string {
  return machine ? "m:" + machine.nodeId : "local";
}

/** Whether library commands reach this machine: the connected host sends them, and the machine has not refused them. */
export function servesArtifactLibrary(feed: ArtifactsFeed, machine: MachineRef | null): boolean {
  return feed.available && (machine === null ? feed.library : feed.remote && feed.remoteLibrary && !feed.outdated.includes(artifactsScopeKey(machine)));
}

/** The machine is too old for the library: its artifacts can only be listed. */
export function isOutdated(view: { readonly reason?: string | undefined }): boolean {
  return view.reason === "remote_outdated" || view.reason === "remote_unsupported";
}

export function hasPinnedVersions(artifact: ArtifactRecord): boolean {
  return (artifact.pinnedCount ?? 0) > 0;
}

/** One change of a machine's artifacts, or "started": the feed began anew, and changes before it went unheard. */
export type ArtifactFeedEvent = "started" | { readonly artifact: ArtifactRecord; readonly deleted: boolean };

interface ScopeState {
  readonly key: string;
  readonly machine: MachineRef | null;
  /** Views that list the machine; its list is read and kept only while there are some. */
  users: number;
  /** The artifacts views hold one by one, on the same subscription. */
  readonly records: ArtifactRecordHolds;
  /** The filtered parts of its artifacts views read page by page, on the same subscription. */
  readonly windows: ArtifactWindows;
  /** The library counts views hold, on the same subscription. */
  readonly facets: ArtifactFacetHolds;
  /** Who hears every change of the machine without holding anything of it (watchUpdates). */
  readonly listeners: Set<(event: ArtifactFeedEvent) => void>;
  subId: string | null;
  /** Bumped by every (re)subscription, stop and list read, so a late list answer of an older one is dropped. */
  epoch: number;
  byId: Map<string, ArtifactRecord>;
  listing: boolean;
  /** Changed (fresh) or deleted by the feed while a list was being read: the feed is newer than the list. */
  fresh: Set<string>;
  deleted: Set<string>;
  tombstones: Set<string>;
  status: ArtifactsScopeStatus;
  message: string | null;
  /** Bumped by every change a view can see; the published list is reused while it stays (ART-UX: one machine's
   * answer re-renders only that machine's section, never the others). */
  revision: number;
  published: { readonly revision: number; readonly list: ArtifactsScopeList } | null;
}

export class ArtifactsFeedController {
  private feed: ArtifactsFeed = EMPTY_ARTIFACTS_FEED;
  private readonly watchers = new Set<(feed: ArtifactsFeed) => void>();
  private readonly scopes = new Map<string, ScopeState>();
  private open = false;
  private stopStatus: (() => void) | null = null;

  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly statusFeed: HostStatusFeedSource;
  private readonly read: (frame: ArtifactPageRequest | ArtifactFacetsRequest | ArtifactGetRequest) => Promise<CommandResult>;
  private readonly timers: ArtifactTimers;
  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: (prefix: string) => string,
    statusFeed: HostStatusFeedSource,
    read: (frame: ArtifactPageRequest | ArtifactFacetsRequest | ArtifactGetRequest) => Promise<CommandResult>,
    timers: ArtifactTimers,
  ) {
    this.timers = timers;
    this.send = send;
    this.nextSubId = nextSubId;
    this.statusFeed = statusFeed;
    this.read = async (frame) => {
      const result = await read(frame);
      if (!result.ok && frame.machine && (frame.type === "artifact_query" || frame.type === "artifact_facets") && isOutdated({ reason: result.error?.reason })) this.setOutdated(frame.machine, true);
      return result;
    };
  }

  /** Remembers what a machine said until the connection, or that machine's feed, starts anew. */
  private setOutdated(machine: MachineRef | null, outdated: boolean): void {
    const key = artifactsScopeKey(machine);
    if (this.feed.outdated.includes(key) === outdated) return;
    this.publish({ ...this.feed, outdated: outdated ? [...this.feed.outdated, key] : this.feed.outdated.filter((one) => one !== key) });
  }

  get current(): ArtifactsFeed { return this.feed; }

  watch(cb: (feed: ArtifactsFeed) => void): () => void {
    this.watchers.add(cb);
    this.ensureStatus();
    cb(this.feed);
    return () => {
      this.watchers.delete(cb);
      this.maybeStopStatus();
    };
  }

  /** Keeps one machine's artifacts listed and live until the returned release runs. */
  use(machine: MachineRef | null): () => void {
    const scope = this.scopeOf(machine);
    scope.users += 1;
    if (scope.users === 1) {
      if (scope.subId === null) this.start(scope);
      else this.startList(scope);
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      scope.users -= 1;
      if (scope.users > 0) return;
      this.dropList(scope);
      this.stopUnused(scope);
      this.publishScopes();
      this.maybeStopStatus();
    };
  }

  /** Keeps one artifact read and live, without listing its machine, until the returned release runs. changed runs
   * whenever record() has a new view of it. */
  useRecord(machine: MachineRef | null, artifactId: string, changed: () => void): () => void {
    const scope = this.scopeOf(machine);
    const unused = this.isUnused(scope);
    const forget = scope.records.hold(artifactId, changed);
    if (unused) this.start(scope);
    else if (scope.subId !== null) scope.records.ensure(artifactId, scope.status === "ready" && !scope.listing ? scope.byId.get(artifactId) : undefined);
    else if (this.feed.known) scope.records.unavailable(scope.message);
    return this.releaseOnce(scope, forget);
  }

  /** The view of an artifact some view holds (useRecord); the same object until it changes. */
  record(machine: MachineRef | null, artifactId: string): ArtifactRecordView {
    return this.scopes.get(artifactsScopeKey(machine))?.records.view(artifactId) ?? EMPTY_ARTIFACT_RECORD;
  }

  /** Keeps a window on one machine's artifacts read and live until the returned release runs. It reads one page; the
   * next ones only on loadMore. changed runs whenever window() has a new view of it. */
  useWindow(machine: MachineRef | null, source: ArtifactPageSource, changed: () => void): () => void {
    const scope = this.scopeOf(machine);
    const unused = this.isUnused(scope);
    const forget = scope.windows.hold(source, changed);
    if (unused) this.start(scope);
    else if (scope.subId !== null) scope.windows.get(source)?.ensure();
    else if (this.feed.known) scope.windows.get(source)?.unavailable(scope.message);
    return this.releaseOnce(scope, forget);
  }

  /** The view of a window some view holds (useWindow); the same object until it changes. */
  window(machine: MachineRef | null, source: ArtifactPageSource): ArtifactWindowView {
    return this.scopes.get(artifactsScopeKey(machine))?.windows.get(source)?.view ?? EMPTY_ARTIFACT_WINDOW;
  }

  /** Reads a held window's next page, or again the one that failed, and subscribes again where the machine refused. One
   * page at a time: nothing while one is read, nor while there is no connection (onOpen starts over). */
  loadMore(machine: MachineRef | null, source: ArtifactPageSource): void {
    const scope = this.scopes.get(artifactsScopeKey(machine));
    const window = scope?.windows.get(source);
    if (!scope || !window || !this.open) return;
    if (scope.subId === null) this.start(scope);
    else window.loadMore();
  }

  /** Keeps one filter's library counts read and live until the returned release runs. changed runs whenever facets() has
   * a new view of them. */
  useFacets(machine: MachineRef | null, filter: ArtifactLibraryFilter, changed: () => void): () => void {
    const scope = this.scopeOf(machine);
    const unused = this.isUnused(scope);
    const forget = scope.facets.hold(filter, changed);
    if (unused) this.start(scope);
    else if (scope.subId !== null) scope.facets.ensure(filter);
    else if (this.feed.known) scope.facets.unavailable(scope.message);
    return this.releaseOnce(scope, forget);
  }

  /** The view of the counts some view holds (useFacets); the same object until they change. */
  facets(machine: MachineRef | null, filter: ArtifactLibraryFilter): ArtifactFacetsView {
    return this.scopes.get(artifactsScopeKey(machine))?.facets.view(filter) ?? EMPTY_ARTIFACT_FACETS;
  }

  /** Tells every change of one machine's artifacts until the returned release runs, whether or not a view shows any.
   * Nothing is listed or read for it. */
  watchUpdates(machine: MachineRef | null, listener: (event: ArtifactFeedEvent) => void): () => void {
    const scope = this.scopeOf(machine);
    const unused = this.isUnused(scope);
    scope.listeners.add(listener);
    if (unused) this.start(scope);
    else if (scope.subId !== null) listener("started");
    return this.releaseOnce(scope, () => scope.listeners.delete(listener));
  }

  /** Subscribes again and reads anew all that views list or hold of the machine. */
  retry(machine: MachineRef | null): void {
    const scope = this.scopes.get(artifactsScopeKey(machine));
    if (!scope || this.isUnused(scope)) return;
    this.setOutdated(machine, false);
    if (!this.isUnused(scope)) this.start(scope);
  }

  onOpen() {
    this.open = true;
    if (this.feed.outdated.length > 0) this.publish({ ...this.feed, outdated: [] });
    for (const scope of this.scopes.values()) { scope.subId = null; this.start(scope); }
  }

  onClosed() {
    this.open = false;
    for (const scope of this.scopes.values()) { scope.subId = null; scope.epoch += 1; scope.listing = false; scope.records.dropReads(); scope.windows.stop(); scope.facets.stop(); }
  }

  /** True when the frame belonged to one of this controller's subscriptions. */
  onFrame(frame: HostFrame): boolean {
    const subId = "subId" in frame ? frame.subId : undefined;
    if (typeof subId !== "string") return false;
    let scope: ScopeState | undefined;
    for (const candidate of this.scopes.values()) if (candidate.subId === subId) { scope = candidate; break; }
    if (!scope) return false;
    if (frame.type === "artifact_updated") {
      for (const listener of scope.listeners) listener({ artifact: frame.artifact, deleted: frame.deleted === true });
      scope.records.onUpdated(frame.artifact, frame.deleted === true);
      scope.windows.onUpdated(frame.artifact, frame.deleted === true);
      scope.facets.onUpdated();
      if (scope.users === 0) return true;
      const id = frame.artifact.artifactId;
      if (frame.deleted) {
        scope.byId.delete(id);
        scope.tombstones.add(id);
        if (scope.listing) { scope.deleted.add(id); scope.fresh.delete(id); }
      } else {
        scope.tombstones.delete(id);
        const known = scope.byId.get(id);
        if (!known || known.updatedAtMs <= frame.artifact.updatedAtMs) scope.byId.set(id, frame.artifact);
        if (scope.listing) { scope.fresh.add(id); scope.deleted.delete(id); }
      }
      this.changed(scope);
    } else if (frame.type === "error") {
      scope.subId = null;
      if (frame.code === "artifacts_resync") {
        this.setOutdated(scope.machine, false);
        this.start(scope);
      } else {
        scope.epoch += 1;
        scope.listing = false;
        this.unavailable(scope, frame.message || frame.code);
      }
    }
    return true;
  }

  /** The machine's scope, made when no view uses it yet. The status watch opens first: it may replay a status at once,
   * which would start a scope that is already there a second time. */
  private scopeOf(machine: MachineRef | null): ScopeState {
    this.ensureStatus();
    const key = artifactsScopeKey(machine);
    let scope = this.scopes.get(key);
    if (!scope) {
      scope = {
        key, machine: machine ?? null, users: 0, records: new ArtifactRecordHolds(machine ?? null, this.read), windows: new ArtifactWindows(machine ?? null, this.read),
        facets: new ArtifactFacetHolds(machine ?? null, this.read, this.timers), listeners: new Set(), subId: null, epoch: 0,
        byId: new Map(), listing: false, fresh: new Set(), deleted: new Set(), tombstones: new Set(), status: "loading", message: null, revision: 0, published: null,
      };
      this.scopes.set(key, scope);
    }
    return scope;
  }

  private canServe(scope: ScopeState): boolean {
    return this.open && this.feed.available && (scope.machine === null || this.feed.remote);
  }

  private start(scope: ScopeState) {
    if (!this.feed.known) return;
    if (scope.subId && this.open) this.send({ type: "unsubscribe", subId: scope.subId });
    scope.subId = null;
    scope.epoch += 1;
    scope.records.dropReads();
    if (!this.canServe(scope)) {
      scope.listing = false;
      this.unavailable(scope, null);
      return;
    }
    scope.subId = this.nextSubId("artifacts");
    const subscribe: ClientFrame = scope.machine
      ? { type: "subscribe_artifacts", subId: scope.subId, machine: scope.machine }
      : { type: "subscribe_artifacts", subId: scope.subId };
    this.send(subscribe);
    if (scope.users > 0) this.startList(scope);
    scope.records.readAll();
    scope.windows.start();
    scope.facets.start();
    for (const listener of scope.listeners) listener("started");
  }

  /** Reads the machine's list on the open subscription. */
  private startList(scope: ScopeState) {
    scope.epoch += 1;
    if (scope.byId.size === 0) scope.status = "loading";
    this.changed(scope);
    void this.readAll(scope, scope.epoch);
  }

  /** No view lists the machine any more: forget its list and any list answer on its way. */
  private dropList(scope: ScopeState) {
    scope.epoch += 1;
    scope.listing = false;
    scope.byId.clear();
    scope.fresh.clear();
    scope.deleted.clear();
    scope.tombstones.clear();
    scope.published = null;
    // Without a subscription the message says why there is none, which held records still show.
    if (scope.subId !== null) { scope.status = "loading"; scope.message = null; }
  }

  private isUnused(scope: ScopeState): boolean {
    return scope.users === 0 && scope.records.size === 0 && scope.windows.size === 0 && scope.facets.size === 0 && scope.listeners.size === 0;
  }

  /** The release of a record, window or counts hold; only its first call counts. */
  private releaseOnce(scope: ScopeState, forget: () => void): () => void {
    let released = false;
    return () => {
      if (released) return;
      released = true;
      forget();
      this.stopUnused(scope);
      this.maybeStopStatus();
    };
  }

  /** Ends the subscription of a scope no view lists or holds anything of. */
  private stopUnused(scope: ScopeState) {
    if (!this.isUnused(scope)) return;
    if (scope.subId && this.open) this.send({ type: "unsubscribe", subId: scope.subId });
    scope.subId = null;
    scope.epoch += 1;
    scope.facets.stop();
    this.scopes.delete(scope.key);
  }

  private unavailable(scope: ScopeState, message: string | null) {
    scope.status = "unavailable";
    scope.message = message;
    scope.records.unavailable(message);
    scope.windows.unavailable(message);
    scope.facets.unavailable(message);
    if (scope.users > 0) this.changed(scope);
  }

  private async readAll(scope: ScopeState, epoch: number) {
    scope.listing = true;
    scope.fresh.clear();
    scope.deleted.clear();
    const listed = new Map<string, ArtifactRecord>();
    let cursor: string | null = null;
    for (let page = 0; page < MAX_PAGES; page += 1) {
      const result: CommandResult = await this.read({ type: "artifact_list", limit: ARTIFACT_LIST_PAGE, ...(cursor ? { cursor } : {}), ...(scope.machine ? { machine: scope.machine } : {}) });
      if (scope.epoch !== epoch || this.scopes.get(scope.key) !== scope) return;
      if (!result.ok) {
        scope.listing = false;
        scope.status = "unavailable";
        scope.message = result.error?.message ?? null;
        this.changed(scope);
        return;
      }
      const { artifacts, nextCursor } = artifactListPage(result);
      for (const artifact of artifacts) listed.set(artifact.artifactId, artifact);
      cursor = nextCursor;
      if (!cursor) break;
    }
    // Deleted while no feed reached this client (offline, a resync): only a complete re-list shows its absence.
    if (!cursor) for (const id of scope.byId.keys()) if (!listed.has(id) && !scope.fresh.has(id)) scope.tombstones.add(id);
    const next = new Map<string, ArtifactRecord>();
    for (const [id, artifact] of listed) if (!scope.deleted.has(id)) next.set(id, artifact);
    for (const id of scope.fresh) {
      const live = scope.byId.get(id);
      const fromList = next.get(id);
      if (live && (!fromList || fromList.updatedAtMs <= live.updatedAtMs)) next.set(id, live);
    }
    scope.byId = next;
    scope.listing = false;
    scope.fresh.clear();
    scope.deleted.clear();
    scope.status = "ready";
    scope.message = null;
    this.changed(scope);
  }

  private ensureStatus() {
    if (this.stopStatus) return;
    this.stopStatus = this.statusFeed.watch((status, event) => {
      if (status === null && event !== "error") return;
      const available = status?.artifacts === true;
      const { remoteArtifacts: remote, remoteArtifactLibrary: remoteLibrary } = extractRemoteHostCapabilities(status);
      const library = status?.artifactLibrary === true;
      const shares = status?.artifactShares === true;
      const ai = status?.artifactAi === true;
      const changed = !this.feed.known || available !== this.feed.available || remote !== this.feed.remote
        || library !== this.feed.library || remoteLibrary !== this.feed.remoteLibrary;
      this.feed = { ...this.feed, known: true, available, remote, library, remoteLibrary, shares, ai };
      if (changed) for (const scope of this.scopes.values()) this.start(scope);
      this.publish(this.feed);
    });
  }

  private maybeStopStatus() {
    if (this.watchers.size > 0 || this.scopes.size > 0) return;
    this.stopStatus?.();
    this.stopStatus = null;
    this.feed = EMPTY_ARTIFACTS_FEED;
  }

  private changed(scope: ScopeState) {
    scope.revision += 1;
    this.publishScopes();
  }

  /** Publishes the listed scopes; a scope whose revision did not move keeps its published list object. */
  private publishScopes() {
    const scopes: Record<string, ArtifactsScopeList> = {};
    for (const scope of this.scopes.values()) {
      if (scope.users === 0) continue;
      if (scope.published === null || scope.published.revision !== scope.revision) {
        const list = { status: scope.status, artifacts: [...scope.byId.values()].sort(newestFirst), deletedArtifactIds: [...scope.tombstones], message: scope.message, machine: scope.machine };
        const previous = scope.published?.list;
        // Same status, message and records (a resubscribe that read the same list): keep the old object.
        const same = previous !== undefined && previous.status === list.status && previous.message === list.message &&
          previous.artifacts.length === list.artifacts.length && previous.artifacts.every((a, i) => sameRecord(a, list.artifacts[i])) &&
          previous.deletedArtifactIds.length === list.deletedArtifactIds.length && previous.deletedArtifactIds.every((id, i) => id === list.deletedArtifactIds[i]);
        scope.published = { revision: scope.revision, list: same ? previous : list };
      }
      scopes[scope.key] = scope.published.list;
    }
    this.publish({ ...this.feed, scopes });
  }

  private publish(feed: ArtifactsFeed) {
    this.feed = feed;
    for (const cb of this.watchers) cb(feed);
  }
}
