// The artifacts of one machine that views show one at a time (a turn's chip, an open viewer): each held artifact is
// read once with artifact_get and kept current from the machine's artifact_updated frames, however many views hold it.
// ArtifactsFeedController (artifactsFeed.ts) owns the subscription and says when to read, when the answers on their way
// no longer count, and why the machine cannot be asked. Nothing is kept for an artifact no view holds.
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";

/** artifact_get as the controller sends it (HostClient.command adds reqId and the request key). */
export interface ArtifactGetRequest {
  readonly type: "artifact_get";
  readonly artifactId: string;
  readonly machine?: MachineRef;
}

export interface ArtifactRecordView {
  readonly status: "loading" | "ready" | "unavailable";
  /** The last known record; it stays while the artifact is read again or cannot be read. Null once deleted. */
  readonly record: ArtifactRecord | null;
  /** The machine said it deleted the artifact, or that it has none by this id. */
  readonly deleted: boolean;
  /** Why the artifact is unavailable (the host's or the machine's reason). */
  readonly message: string | null;
}

export const EMPTY_ARTIFACT_RECORD: ArtifactRecordView = { status: "loading", record: null, deleted: false, message: null };

/** The same artifact as a view shows it (a new read returns new objects for unchanged records). */
export function sameRecord(a: ArtifactRecord, b: ArtifactRecord | undefined): boolean {
  return b !== undefined && (a === b || (a.artifactId === b.artifactId && a.updatedAtMs === b.updatedAtMs &&
    a.latestVersion === b.latestVersion && a.title === b.title && a.kind === b.kind && a.status === b.status &&
    a.starred === b.starred && a.versionCount === b.versionCount && a.pinnedCount === b.pinnedCount &&
    a.purpose === b.purpose && a.purposeSource === b.purposeSource && a.archivedAtMs === b.archivedAtMs && a.lastOpenedAtMs === b.lastOpenedAtMs &&
    (a.projectId ?? null) === (b.projectId ?? null) && (a.threadId ?? null) === (b.threadId ?? null)));
}

/** One artifact_get on its way; heard is set when a live frame named the artifact since it was sent. */
interface RecordRead {
  heard: boolean;
}

interface HeldRecord {
  readonly watchers: Set<{ readonly changed: () => void }>;
  view: ArtifactRecordView;
  /** The read whose answer still counts; an answer to any other read is dropped. */
  read: RecordRead | null;
}

export class ArtifactRecordHolds {
  private readonly held = new Map<string, HeldRecord>();
  private readonly machine: MachineRef | null;
  private readonly get: (frame: ArtifactGetRequest) => Promise<CommandResult>;
  constructor(machine: MachineRef | null, get: (frame: ArtifactGetRequest) => Promise<CommandResult>) {
    this.machine = machine;
    this.get = get;
  }

  get size(): number { return this.held.size; }

  view(artifactId: string): ArtifactRecordView {
    return this.held.get(artifactId)?.view ?? EMPTY_ARTIFACT_RECORD;
  }

  /** Keeps one artifact until the returned release runs; changed runs whenever its view did. */
  hold(artifactId: string, changed: () => void): () => void {
    let entry = this.held.get(artifactId);
    if (!entry) {
      entry = { watchers: new Set(), view: EMPTY_ARTIFACT_RECORD, read: null };
      this.held.set(artifactId, entry);
    }
    const { watchers } = entry;
    const watcher = { changed };
    watchers.add(watcher);
    return () => {
      if (watchers.delete(watcher) && watchers.size === 0) this.held.delete(artifactId);
    };
  }

  /** Reads a held artifact unless it is known or being read; known is its record when a live list already has it. */
  ensure(artifactId: string, known: ArtifactRecord | undefined): void {
    const entry = this.held.get(artifactId);
    if (!entry || entry.read !== null || entry.view.status === "ready") return;
    if (known) this.show(entry, { status: "ready", record: known, deleted: false, message: null });
    else void this.readOne(artifactId, entry);
  }

  /** A new subscription: what changed before it may have been missed, so every held artifact is read again. */
  readAll(): void {
    for (const [artifactId, entry] of this.held) void this.readOne(artifactId, entry);
  }

  /** The subscription ended: the answers on their way no longer count. The views keep what they show. */
  dropReads(): void {
    for (const entry of this.held.values()) entry.read = null;
  }

  /** The machine cannot be asked; the last known records stay. */
  unavailable(message: string | null): void {
    for (const entry of this.held.values()) {
      entry.read = null;
      this.show(entry, { ...entry.view, status: "unavailable", message });
    }
  }

  onUpdated(artifact: ArtifactRecord, deleted: boolean): void {
    const entry = this.held.get(artifact.artifactId);
    if (!entry) return;
    if (entry.read) entry.read.heard = true;
    const known = entry.view.record;
    const record = known && known.updatedAtMs > artifact.updatedAtMs ? known : artifact;
    this.show(entry, { status: "ready", record: deleted ? null : record, deleted, message: null });
  }

  private async readOne(artifactId: string, entry: HeldRecord): Promise<void> {
    const read: RecordRead = { heard: false };
    entry.read = read;
    if (entry.view.record === null && !entry.view.deleted) this.show(entry, EMPTY_ARTIFACT_RECORD);
    const result = await this.get({ type: "artifact_get", artifactId, ...(this.machine ? { machine: this.machine } : {}) });
    if (entry.read !== read || this.held.get(artifactId) !== entry) return;
    entry.read = null;
    const value = result.value as { readonly artifactDetail?: { readonly artifact?: ArtifactRecord } } | undefined;
    const artifact = result.ok ? value?.artifactDetail?.artifact : undefined;
    // The feed spoke while the artifact was read: only a newer record says more than it did.
    if (read.heard && (!artifact || entry.view.record === null || artifact.updatedAtMs <= entry.view.record.updatedAtMs)) return;
    if (artifact) this.show(entry, { status: "ready", record: artifact, deleted: false, message: null });
    else if (result.error?.reason === "not_found") this.show(entry, { status: "ready", record: null, deleted: true, message: null });
    else this.show(entry, { ...entry.view, status: "unavailable", message: result.error?.message ?? null });
  }

  /** Shows a view that differs from the shown one, and tells the views that hold the artifact. */
  private show(entry: HeldRecord, next: ArtifactRecordView): void {
    const { view } = entry;
    const record = view.record !== null && next.record !== null && sameRecord(view.record, next.record) ? view.record : next.record;
    if (view.status === next.status && view.record === record && view.deleted === next.deleted && view.message === next.message) return;
    entry.view = { ...next, record };
    for (const watcher of entry.watchers) watcher.changed();
  }
}
