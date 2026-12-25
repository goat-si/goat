// GOAT Artifacts P1-D: the UI socket's artifact commands (docs/design/artifacts-p1d.md section 2) for the shell's
// views, and React access to the artifacts feed (host/artifacts.ts). Every command may name another machine: the
// connected host forwards it there when it says remoteArtifacts.
import { useSyncExternalStore } from "react";
import type { ArtifactPreviewsValue, ArtifactDeletedValue, ArtifactSavedValue, ArtifactRecord, ArtifactRender, ArtifactRenderShell, ArtifactShareAction, ArtifactSharesValue, ArtifactVersionRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { EMPTY_ARTIFACTS_FEED, artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";
import type { CommandResult } from "../host/wire.ts";
import { webT } from "../i18n/index.ts";
import { forgetDeletedArtifact } from "./offline/deferredCopies.ts";

/** An artifact and the machine that owns it (null: this machine). */
export interface ArtifactRef {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
}

export interface ArtifactDetail {
  readonly artifact: ArtifactRecord;
  /** Retained versions, newest first. */
  readonly versions: readonly ArtifactVersionRecord[];
}

export interface ArtifactText {
  readonly artifact: ArtifactRecord;
  readonly version: ArtifactVersionRecord;
  readonly text: string;
}

export interface ArtifactWrite {
  readonly artifact: ArtifactRecord;
  readonly version: ArtifactVersionRecord;
  readonly replayed: boolean;
}

export type ArtifactAnswer<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly message: string; readonly reason: string | null };

type Command = (body: never, clientRequestId?: string) => Promise<CommandResult>;

function machineField(machine: MachineRef | null | undefined): { readonly machine?: MachineRef } {
  return machine ? { machine } : {};
}

function answer<T>(result: CommandResult, pick: (value: Record<string, unknown>) => unknown, fallback: string): ArtifactAnswer<T> {
  if (!result.ok) return { ok: false, message: result.error?.message ?? fallback, reason: result.error?.reason ?? null };
  const value = pick((result.value ?? {}) as Record<string, unknown>);
  if (value === undefined || value === null) return { ok: false, message: fallback, reason: null };
  return { ok: true, value: value as T };
}

function send(client: HostClient, body: Record<string, unknown>, clientRequestId?: string): Promise<CommandResult> {
  return (client.command as unknown as Command)(body as never, clientRequestId);
}

export function getArtifact(client: HostClient, ref: ArtifactRef): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_get", artifactId: ref.artifactId, ...machineField(ref.machine) })
    .then((r) => answer<ArtifactDetail>(r, (v) => v.artifactDetail, webT("appError.artifactRead")));
}

export function readArtifactText(client: HostClient, ref: ArtifactRef, version: number | null): Promise<ArtifactAnswer<ArtifactText>> {
  return send(client, { type: "artifact_read_text", artifactId: ref.artifactId, ...(version !== null ? { version } : {}), ...machineField(ref.machine) })
    .then((r) => answer<ArtifactText>(r, (v) => v.artifactText, webT("appError.artifactRead")));
}

export interface CreateArtifactInput {
  readonly title: string;
  readonly kind: string;
  readonly text: string;
  readonly projectId?: string | null;
  readonly threadId?: string | null;
  readonly machine?: MachineRef | null;
}

/** A new artifact; the request key makes a retry after a lost answer replay instead of writing twice. */
export function createArtifact(client: HostClient, input: CreateArtifactInput, clientRequestId: string): Promise<ArtifactAnswer<ArtifactWrite>> {
  return send(client, {
    type: "artifact_create", title: input.title, kind: input.kind, text: input.text,
    ...(input.projectId ? { projectId: input.projectId } : {}),
    ...(input.threadId ? { threadId: input.threadId } : {}),
    ...machineField(input.machine),
  }, clientRequestId).then((r) => answer<ArtifactWrite>(r, (v) => v.artifactWrite, webT("appError.artifactSave")));
}

export interface PromoteArtifactInput {
  readonly threadId: string;
  readonly path: string;
  readonly title?: string | null;
  readonly machine?: MachineRef | null;
}

/** Copies one of the thread's files (workspace, thread or scratch folder) into a new artifact. */
export function promoteArtifact(client: HostClient, input: PromoteArtifactInput, clientRequestId: string): Promise<ArtifactAnswer<ArtifactWrite>> {
  return send(client, {
    type: "artifact_promote", threadId: input.threadId, path: input.path,
    ...(input.title ? { title: input.title } : {}),
    ...machineField(input.machine),
  }, clientRequestId).then((r) => answer<ArtifactWrite>(r, (v) => v.artifactWrite, webT("appError.artifactPageSave")));
}

/** Makes version latest+1 with the text of 'version'; history is kept. */
export function restoreArtifactVersion(client: HostClient, ref: ArtifactRef, version: number, expectedVersion: number, clientRequestId: string): Promise<ArtifactAnswer<ArtifactWrite>> {
  return send(client, { type: "artifact_restore", artifactId: ref.artifactId, version, expectedVersion, ...machineField(ref.machine) }, clientRequestId)
    .then((r) => answer<ArtifactWrite>(r, (v) => v.artifactWrite, webT("appError.artifactRestore")));
}

/** Holds a version through retention (pinned) or lets retention drop it again; answers the versions as they now are. */
export function setArtifactVersionPinned(client: HostClient, ref: ArtifactRef, version: number, pinned: boolean): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_set_pinned", artifactId: ref.artifactId, version, pinned, ...machineField(ref.machine) })
    .then((r) => answer<ArtifactDetail>(r, (v) => v.artifactDetail, webT("appError.artifactPin")));
}

export function deleteArtifact(client: HostClient, ref: ArtifactRef, expectedVersion: number, clientRequestId: string): Promise<ArtifactAnswer<ArtifactDeletedValue>> {
  return send(client, { type: "artifact_delete", artifactId: ref.artifactId, expectedVersion, ...machineField(ref.machine) }, clientRequestId)
    .then((r) => {
      const deleted = answer<ArtifactDeletedValue>(r, (v) => v.artifactDeleted, webT("appError.artifactDelete"));
      if (deleted.ok) forgetDeletedArtifact(ref.machine, ref.artifactId);
      return deleted;
    });
}

export function renameArtifact(client: HostClient, ref: ArtifactRef, title: string): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_rename", artifactId: ref.artifactId, title, ...machineField(ref.machine) })
    .then((r) => answer(r, (v) => v.artifactDetail, webT("appError.artifactRename")));
}

export function updateArtifactText(client: HostClient, ref: ArtifactRef, expectedVersion: number, text: string, clientRequestId: string): Promise<ArtifactAnswer<ArtifactWrite>> {
  return send(client, { type: "artifact_update", artifactId: ref.artifactId, expectedVersion, text, ...machineField(ref.machine) }, clientRequestId)
    .then((r) => answer(r, (v) => v.artifactWrite, webT("appError.artifactSave")));
}

export function setArtifactStarred(client: HostClient, ref: ArtifactRef, starred: boolean): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_set_starred", artifactId: ref.artifactId, starred, ...machineField(ref.machine) })
    .then((r) => answer(r, (v) => v.artifactDetail, webT("appError.artifactStar")));
}

/** Puts an artifact away or back; its versions and its updated time stay. */
export function setArtifactArchived(client: HostClient, ref: ArtifactRef, archived: boolean): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_set_archived", artifactId: ref.artifactId, archived, ...machineField(ref.machine) })
    .then((r) => answer(r, (v) => v.artifactDetail, webT("appError.artifactArchive")));
}

/** What the artifact is for, as the person says; null returns to the host's own rule. */
export function setArtifactPurpose(client: HostClient, ref: ArtifactRef, purpose: string | null): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_set_purpose", artifactId: ref.artifactId, purpose, ...machineField(ref.machine) })
    .then((r) => answer(r, (v) => v.artifactDetail, webT("appError.artifactPurpose")));
}

/** The readable beginning of up to 40 versions. */
export function readArtifactPreviews(client: HostClient, machine: MachineRef | null, versionIds: readonly string[]): Promise<ArtifactAnswer<ArtifactPreviewsValue>> {
  return send(client, { type: "artifact_previews", versionIds, ...machineField(machine) })
    .then((r) => answer(r, (v) => v.artifactPreviews, webT("appError.artifactOpen")));
}

/** Says that a person opened the artifact, for the library's recently opened view. */
export function markArtifactOpened(client: HostClient, ref: ArtifactRef): Promise<ArtifactAnswer<ArtifactDetail>> {
  return send(client, { type: "artifact_mark_opened", artifactId: ref.artifactId, ...machineField(ref.machine) })
    .then((r) => answer(r, (v) => v.artifactDetail, webT("appError.artifactOpen")));
}

export function saveArtifactToWorkspace(client: HostClient, ref: ArtifactRef, input: { readonly threadId: string; readonly path: string; readonly version?: number; readonly overwrite?: boolean }, clientRequestId: string): Promise<ArtifactAnswer<ArtifactSavedValue>> {
  return send(client, { type: "artifact_save_to_workspace", artifactId: ref.artifactId, ...input, ...machineField(ref.machine) }, clientRequestId)
    .then((r) => answer(r, (v) => v.artifactSaved, webT("appError.artifactSaveWorkspace")));
}

/** Sharing by link (docs/design/artifacts-publish.md; share/shareStore.ts): reviews a version, creates or ends a link, and answers every live
 * link. For artifacts of the window's own machine only, so it names no machine. */
export function shareArtifact(client: HostClient, artifactId: string, action: ArtifactShareAction): Promise<ArtifactAnswer<ArtifactSharesValue>> {
  return send(client, { type: "artifact_share", artifactId, action })
    .then((r) => answer(r, (v) => v.artifactShares, ""));
}

/** The runtime this window's shell runs in, for the frame's frame-ancestors (P1-C section 3). */
export function artifactRenderShell(): ArtifactRenderShell {
  const desktop = typeof window !== "undefined" && window.goat2Desktop !== undefined;
  return { kind: desktop ? "desktop" : "web", origin: typeof window !== "undefined" ? window.location.origin : "" };
}

/** ai only for a host that says artifactAi: an older one refuses the field. */
export function openArtifactRender(client: HostClient, ref: ArtifactRef, version: number, storage: boolean, ai = false): Promise<ArtifactAnswer<ArtifactRender>> {
  return send(client, {
    type: "artifact_render_open", artifactId: ref.artifactId, version, shell: artifactRenderShell(),
    ...(storage || ai ? { capabilities: { storage, ...(ai ? { ai } : {}) } } : {}),
    ...machineField(ref.machine),
  }).then((r) => answer<ArtifactRender>(r, (v) => v.artifactRender, webT("appError.artifactOpen")));
}

const subscribers = new WeakMap<HostClient, { readonly subscribe: (cb: () => void) => () => void; latest: ArtifactsFeed }>();

function feedSource(client: HostClient) {
  let source = subscribers.get(client);
  if (!source) {
    const created = {
      latest: EMPTY_ARTIFACTS_FEED,
      subscribe: (cb: () => void) => client.watchArtifacts((feed) => { created.latest = feed; cb(); }),
    };
    subscribers.set(client, created);
    source = created;
  }
  return source;
}

/** The artifacts feed: whether the host has artifacts, and every machine scope some view keeps live. */
export function useArtifactsFeed(client: HostClient | null): ArtifactsFeed {
  const source = client ? feedSource(client) : null;
  return useSyncExternalStore(
    source ? source.subscribe : noopSubscribe,
    () => source?.latest ?? EMPTY_ARTIFACTS_FEED,
    () => EMPTY_ARTIFACTS_FEED,
  );
}

function noopSubscribe(): () => void {
  return () => {};
}

export { artifactsScopeKey };
