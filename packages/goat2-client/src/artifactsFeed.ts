// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the shell's view of durable artifacts. One subscribe_artifacts
// per machine scope (this machine, or another machine through the connected host when it says remoteArtifacts), opened
// while some view uses that scope and renewed on reconnect. The list is read once per subscription (artifact_list pages)
// and kept current from artifact_updated (metadata only). An artifacts_resync error means the feed fell behind: the
// scope lists and subscribes again. Nothing is sent before host_status says the host has the store (artifacts/1).
//
// Platform-neutral core (Part 3 slice 5A): Web and Mobile hand it a send callback, a sub-id source, a host-status source
// and a list command; it touches no DOM, React, Electron or React Native API.
import type { ArtifactRecord, ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { extractRemoteHostCapabilities, type HostStatusFrame } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";

/** Why a host-status source called back: a fresh status, the subscription's error, or a reset (reconnect). */
export type HostStatusFeedEvent = "status" | "error" | "reset";

/** The host_status feed a controller follows (Web: HostStatusFeed); replays the latest status on watch. */
export interface HostStatusFeedSource {
  watch(cb: (status: HostStatusFrame | null, event: HostStatusFeedEvent) => void): () => void;
}

/** artifact_list as the controller sends it (HostClient.command adds reqId and the request key). */
export interface ArtifactListRequest {
  readonly type: "artifact_list";
  readonly limit: number;
  readonly cursor?: string;
  readonly machine?: MachineRef;
}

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
  readonly scopes: Readonly<Record<string, ArtifactsScopeList>>;
}

export const EMPTY_ARTIFACTS_FEED: ArtifactsFeed = { known: false, available: false, remote: false, scopes: {} };
const PAGE = 100;
/** A scope reads at most this many pages of 100; older artifacts stay reachable from their thread. */
const MAX_PAGES = 20;

/** "local" for this machine, else the machine's node id. */
export function artifactsScopeKey(machine: MachineRef | null | undefined): string {
  return machine ? "m:" + machine.nodeId : "local";
}

export function hasPinnedVersions(artifact: ArtifactRecord): boolean {
  return (artifact.pinnedCount ?? 0) > 0;
}

function newestFirst(a: ArtifactRecord, b: ArtifactRecord): number {
  return b.createdAtMs - a.createdAtMs || (a.artifactId < b.artifactId ? 1 : a.artifactId > b.artifactId ? -1 : 0);
}

/** The same artifact as a view shows it (a re-list returns new objects for unchanged records). */
function sameRecord(a: ArtifactRecord, b: ArtifactRecord | undefined): boolean {
  return b !== undefined && (a === b || (a.artifactId === b.artifactId && a.updatedAtMs === b.updatedAtMs &&
    a.latestVersion === b.latestVersion && a.title === b.title && a.kind === b.kind && a.status === b.status &&
    a.starred === b.starred && a.versionCount === b.versionCount && a.pinnedCount === b.pinnedCount &&
    (a.projectId ?? null) === (b.projectId ?? null) && (a.threadId ?? null) === (b.threadId ?? null)));
}

interface ScopeState {
  readonly key: string;
  readonly machine: MachineRef | null;
  users: number;
  subId: string | null;
  /** Bumped by every (re)subscription and stop, so a late list answer of an older one is dropped. */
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
  private readonly list: (frame: ArtifactListRequest) => Promise<CommandResult>;
  constructor(
    send: (frame: ClientFrame) => void,
    nextSubId: (prefix: string) => string,
    statusFeed: HostStatusFeedSource,
    list: (frame: ArtifactListRequest) => Promise<CommandResult>,
  ) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.statusFeed = statusFeed;
    this.list = list;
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

  /** Keeps one machine's artifacts live until the returned release runs. */
  use(machine: MachineRef | null): () => void {
    const key = artifactsScopeKey(machine);
    let scope = this.scopes.get(key);
    if (!scope) {
      scope = { key, machine: machine ?? null, users: 0, subId: null, epoch: 0, byId: new Map(), listing: false, fresh: new Set(), deleted: new Set(), tombstones: new Set(), status: "loading", message: null, revision: 0, published: null };
      this.scopes.set(key, scope);
    }
    scope.users += 1;
    this.ensureStatus();
    if (scope.users === 1) this.start(scope);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      const current = this.scopes.get(key);
      if (!current) return;
      current.users -= 1;
      if (current.users > 0) return;
      this.stop(current);
      this.scopes.delete(key);
      this.publishScopes();
      this.maybeStopStatus();
    };
  }

  /** Re-list an existing scope after a failed request without releasing other consumers. */
  retry(machine: MachineRef | null): void {
    const scope = this.scopes.get(artifactsScopeKey(machine));
    if (scope && scope.users > 0) this.start(scope);
  }

  onOpen() {
    this.open = true;
    for (const scope of this.scopes.values()) { scope.subId = null; this.start(scope); }
  }

  onClosed() {
    this.open = false;
    for (const scope of this.scopes.values()) { scope.subId = null; scope.epoch += 1; scope.listing = false; }
  }

  /** True when the frame belonged to one of this controller's subscriptions. */
  onFrame(frame: HostFrame): boolean {
    const subId = "subId" in frame ? frame.subId : undefined;
    if (typeof subId !== "string") return false;
    let scope: ScopeState | undefined;
    for (const candidate of this.scopes.values()) if (candidate.subId === subId) { scope = candidate; break; }
    if (!scope) return false;
    if (frame.type === "artifact_updated") {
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
      if (frame.code === "artifacts_resync") this.start(scope);
      else {
        scope.epoch += 1;
        scope.listing = false;
        scope.status = "unavailable";
        scope.message = frame.message || frame.code;
        this.changed(scope);
      }
    }
    return true;
  }

  private canServe(scope: ScopeState): boolean {
    return this.open && this.feed.available && (scope.machine === null || this.feed.remote);
  }

  private start(scope: ScopeState) {
    if (!this.feed.known) return;
    if (scope.subId && this.open) this.send({ type: "unsubscribe", subId: scope.subId });
    scope.subId = null;
    scope.epoch += 1;
    if (!this.canServe(scope)) {
      scope.listing = false;
      scope.status = "unavailable";
      scope.message = null;
      this.changed(scope);
      return;
    }
    scope.subId = this.nextSubId("artifacts");
    if (scope.byId.size === 0) scope.status = "loading";
    const subscribe: ClientFrame = scope.machine
      ? { type: "subscribe_artifacts", subId: scope.subId, machine: scope.machine }
      : { type: "subscribe_artifacts", subId: scope.subId };
    this.send(subscribe);
    this.changed(scope);
    void this.readAll(scope, scope.epoch);
  }

  private stop(scope: ScopeState) {
    if (scope.subId && this.open) this.send({ type: "unsubscribe", subId: scope.subId });
    scope.subId = null;
    scope.epoch += 1;
  }

  private async readAll(scope: ScopeState, epoch: number) {
    scope.listing = true;
    scope.fresh.clear();
    scope.deleted.clear();
    const listed = new Map<string, ArtifactRecord>();
    let cursor: string | undefined;
    for (let page = 0; page < MAX_PAGES; page += 1) {
      const result = await this.list({ type: "artifact_list", limit: PAGE, ...(cursor ? { cursor } : {}), ...(scope.machine ? { machine: scope.machine } : {}) });
      if (scope.epoch !== epoch || this.scopes.get(scope.key) !== scope) return;
      if (!result.ok) {
        scope.listing = false;
        scope.status = "unavailable";
        scope.message = result.error?.message ?? null;
        this.changed(scope);
        return;
      }
      const value = result.value as { readonly artifactList?: { readonly artifacts?: readonly ArtifactRecord[]; readonly nextCursor?: string | null } } | undefined;
      for (const artifact of value?.artifactList?.artifacts ?? []) listed.set(artifact.artifactId, artifact);
      cursor = value?.artifactList?.nextCursor ?? undefined;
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
      const remote = extractRemoteHostCapabilities(status).remoteArtifacts;
      const changed = !this.feed.known || available !== this.feed.available || remote !== this.feed.remote;
      this.feed = { ...this.feed, known: true, available, remote };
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

  /** Publishes the scopes; a scope whose revision did not move keeps its published list object. */
  private publishScopes() {
    const scopes: Record<string, ArtifactsScopeList> = {};
    for (const scope of this.scopes.values()) {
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
