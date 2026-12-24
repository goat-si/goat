// A filtered, ordered part of one machine's artifacts (one thread's), read page by page and kept live. A window reads one
// page when a view opens it and one more per loadMore, never on its own. What it reads, in which order and which records
// belong to it come from its ArtifactPageSource. ArtifactsFeedController (artifactsFeed.ts) owns the subscription the
// live changes arrive on and says when to start over. A window no view holds is forgotten.
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { ArtifactQueryRequest } from "./artifactLibrary.ts";
import { sameRecord } from "./artifactRecordHolds.ts";
import type { CommandResult } from "./wire.ts";

/** artifact_list as the controller sends it (HostClient.command adds reqId and the request key). */
export interface ArtifactListRequest {
  readonly type: "artifact_list";
  readonly limit: number;
  readonly threadId?: string;
  readonly cursor?: string;
  readonly machine?: MachineRef;
}

/** The commands a page can come from. */
export type ArtifactPageRequest = ArtifactListRequest | ArtifactQueryRequest;

export interface ArtifactPage {
  readonly artifacts: readonly ArtifactRecord[];
  /** Asks for the page after this one; null on the last page. */
  readonly nextCursor: string | null;
}

/** Where a window's pages come from: its filter, its order and the command that reads it. */
export interface ArtifactPageSource {
  /** Names the filter and the order: views of one machine whose sources have the same key share one window. */
  readonly key: string;
  /** The page after this cursor; null for the first page. */
  request(machine: MachineRef | null, cursor: string | null): ArtifactPageRequest;
  page(result: CommandResult): ArtifactPage;
  /** Whether the record belongs to the window. listed: a page or an earlier change already put it there. */
  matches(artifact: ArtifactRecord, listed: boolean): boolean;
  /** The order the pages come in. */
  compare(a: ArtifactRecord, b: ArtifactRecord): number;
}

export interface ArtifactWindowView {
  readonly status: "loading" | "ready" | "unavailable";
  /** The loaded records in the source's order; they stay while the window is read again or cannot be read. */
  readonly artifacts: readonly ArtifactRecord[];
  /** Another page follows the loaded ones. */
  readonly hasMore: boolean;
  /** A page is on its way: the first one, one more, or the first one again after a new subscription. */
  readonly reading: boolean;
  /** Why the window is unavailable or, while it is ready, why the last page could not be read. */
  readonly message: string | null;
  /** The reason code the last page failed with. */
  readonly reason?: string | undefined;
}

export const EMPTY_ARTIFACT_WINDOW: ArtifactWindowView = { status: "loading", artifacts: [], hasMore: false, reading: false, message: null };

/** Artifacts one artifact_list page asks for (the host's most). */
export const ARTIFACT_LIST_PAGE = 100;

/** The order of artifact_list: createdAtMs, then id, newest first. */
export function newestFirst(a: ArtifactRecord, b: ArtifactRecord): number {
  return b.createdAtMs - a.createdAtMs || (a.artifactId < b.artifactId ? 1 : a.artifactId > b.artifactId ? -1 : 0);
}

/** The page an artifact_list answered. */
export function artifactListPage(result: CommandResult): ArtifactPage {
  const value = result.value as { readonly artifactList?: { readonly artifacts?: readonly ArtifactRecord[]; readonly nextCursor?: string | null } } | undefined;
  return { artifacts: value?.artifactList?.artifacts ?? [], nextCursor: value?.artifactList?.nextCursor || null };
}

/** One thread's artifacts, newest first (artifact_list with its threadId, the thread's own id on its machine). */
export function threadArtifactSource(threadId: string): ArtifactPageSource {
  return {
    key: "thread:" + threadId,
    request: (machine, cursor) => ({ type: "artifact_list", limit: ARTIFACT_LIST_PAGE, threadId, ...(cursor !== null ? { cursor } : {}), ...(machine ? { machine } : {}) }),
    page: artifactListPage,
    matches: (artifact) => artifact.threadId === threadId,
    compare: newestFirst,
  };
}

type Read = (request: ArtifactPageRequest) => Promise<CommandResult>;

/** What the feed last said about an artifact while a page was on its way. */
interface Heard {
  readonly artifact: ArtifactRecord;
  readonly deleted: boolean;
}

class ArtifactWindow {
  readonly watchers = new Set<{ readonly changed: () => void }>();
  view = EMPTY_ARTIFACT_WINDOW;
  private readonly rows = new Map<string, ArtifactRecord>();
  /** The last record of the last page read, as that page had it: the loaded range ends there. */
  private end: ArtifactRecord | null = null;
  private cursor: string | null = null;
  /** The first page has been read, ever and on this subscription. */
  private ranged = false;
  private fresh = false;
  /** The subscription the live changes arrive on is open. */
  private live = false;
  /** The page on its way, by what the feed said since it was asked for; an answer to any other read is dropped. */
  private read: Map<string, Heard> | null = null;

  private readonly machine: MachineRef | null;
  private readonly source: ArtifactPageSource;
  private readonly send: Read;
  constructor(machine: MachineRef | null, source: ArtifactPageSource, send: Read) {
    this.machine = machine;
    this.source = source;
    this.send = send;
  }

  /** A new subscription: reads the first page again, which replaces the window when it arrives. */
  start(): void {
    this.live = true;
    this.fresh = false;
    void this.readPage();
  }

  /** The subscription ended: the page on its way no longer counts. The rows stay. */
  stop(): void {
    this.live = false;
    this.read = null;
    this.show({ ...this.view, reading: false });
  }

  unavailable(message: string | null): void {
    this.live = false;
    this.read = null;
    this.show({ ...this.view, status: "unavailable", reading: false, message, reason: undefined });
  }

  /** Reads the next page, or again the one that failed; nothing while a page is on its way or after the last one. */
  loadMore(): void {
    if (!this.live || this.read !== null || (this.fresh && this.cursor === null)) return;
    void this.readPage();
  }

  /** Another view opened the window: reads it when it has not been, or when its last page failed. */
  ensure(): void {
    if (!this.live) this.start();
    else if (this.view.message !== null) this.loadMore();
  }

  onUpdated(artifact: ArtifactRecord, deleted: boolean): void {
    const id = artifact.artifactId;
    const heard = this.read?.get(id);
    if (deleted || !heard || heard.deleted || heard.artifact.updatedAtMs <= artifact.updatedAtMs) this.read?.set(id, { artifact, deleted });
    const known = this.rows.get(id);
    if (!deleted && known && known.updatedAtMs > artifact.updatedAtMs) return;
    // A loaded record stays loaded where its new place is; a new one past the loaded range comes with a later page.
    if (!deleted && this.source.matches(artifact, known !== undefined) && (known || this.inRange(artifact))) this.rows.set(id, artifact);
    else if (!this.rows.delete(id)) return;
    this.showRows({});
  }

  private inRange(artifact: ArtifactRecord): boolean {
    return this.ranged && (this.cursor === null || (this.end !== null && this.source.compare(artifact, this.end) <= 0));
  }

  private async readPage(): Promise<void> {
    const heard = new Map<string, Heard>();
    this.read = heard;
    const first = !this.fresh;
    const { view } = this;
    this.show(view.status === "unavailable" && this.rows.size === 0 ? { ...EMPTY_ARTIFACT_WINDOW, reading: true } : { ...view, reading: true });
    const result = await this.send(this.source.request(this.machine, first ? null : this.cursor));
    if (this.read !== heard) return;
    this.read = null;
    if (!result.ok) {
      this.show({ ...this.view, status: first ? "unavailable" : this.view.status, reading: false, message: result.error?.message || "The artifacts could not be read.", reason: result.error?.reason });
      return;
    }
    const page = this.source.page(result);
    if (first) { this.rows.clear(); this.end = null; }
    this.fresh = true;
    this.ranged = true;
    this.end = page.artifacts.at(-1) ?? this.end;
    // A page that names itself as the next one would be read forever.
    this.cursor = !first && page.nextCursor === this.cursor ? null : page.nextCursor;
    this.merge(page, heard);
    this.showRows({ status: "ready", reading: false, message: null, reason: undefined });
  }

  /** Adds a page to the rows. The feed is newer than the page unless the page's record says otherwise. */
  private merge(page: ArtifactPage, heard: Map<string, Heard>): void {
    for (const artifact of page.artifacts) {
      const id = artifact.artifactId;
      const said = heard.get(id);
      heard.delete(id);
      if (said?.deleted) continue;
      const live = this.rows.get(id) ?? said?.artifact;
      const record = live && live.updatedAtMs >= artifact.updatedAtMs ? live : artifact;
      // The host chose the page's records; only what the feed said later is checked here.
      if (record === artifact || this.source.matches(record, true)) this.rows.set(id, record);
      else this.rows.delete(id);
    }
    // Made or changed while the page was read, and not in it: only what the loaded range now covers.
    for (const [id, { artifact, deleted }] of heard) {
      if (!deleted && !this.rows.has(id) && this.source.matches(artifact, false) && this.inRange(artifact)) this.rows.set(id, artifact);
    }
  }

  private showRows(next: Partial<ArtifactWindowView>): void {
    const artifacts = [...this.rows.values()].sort((a, b) => this.source.compare(a, b));
    const shown = this.view.artifacts;
    const same = shown.length === artifacts.length && shown.every((a, i) => sameRecord(a, artifacts[i]));
    this.show({ ...this.view, ...next, artifacts: same ? shown : artifacts, hasMore: this.cursor !== null });
  }

  /** Shows a view that differs from the shown one, and tells the views that hold the window. */
  private show(next: ArtifactWindowView): void {
    const { view } = this;
    if (view.status === next.status && view.artifacts === next.artifacts && view.hasMore === next.hasMore && view.reading === next.reading && view.message === next.message) return;
    this.view = next;
    for (const watcher of this.watchers) watcher.changed();
  }
}

/** One machine's windows, by their source's key. */
export class ArtifactWindows {
  private readonly held = new Map<string, ArtifactWindow>();
  private readonly machine: MachineRef | null;
  private readonly send: Read;
  constructor(machine: MachineRef | null, send: Read) {
    this.machine = machine;
    this.send = send;
  }

  get size(): number { return this.held.size; }

  get(source: ArtifactPageSource): ArtifactWindow | undefined {
    return this.held.get(source.key);
  }

  /** Keeps the source's window until the returned release runs; changed runs whenever its view did. */
  hold(source: ArtifactPageSource, changed: () => void): () => void {
    let window = this.held.get(source.key);
    if (!window) {
      window = new ArtifactWindow(this.machine, source, this.send);
      this.held.set(source.key, window);
    }
    const kept = window;
    const watcher = { changed };
    kept.watchers.add(watcher);
    return () => {
      if (!kept.watchers.delete(watcher) || kept.watchers.size > 0) return;
      kept.stop();
      this.held.delete(source.key);
    };
  }

  start(): void { for (const window of this.held.values()) window.start(); }
  stop(): void { for (const window of this.held.values()) window.stop(); }
  unavailable(message: string | null): void { for (const window of this.held.values()) window.unavailable(message); }
  onUpdated(artifact: ArtifactRecord, deleted: boolean): void { for (const window of this.held.values()) window.onUpdated(artifact, deleted); }
}
