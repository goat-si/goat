// GOAT 2 bridge for v1's cleanup report and commands (state/server.ts and settings/WorktreeCleanupPreviewPanel.tsx @ 916b5ccc1b2).
import { useAtomValue } from "@effect/atom-react";
import type { StorageCleanupReport, StorageCleanupSettingsPatch } from "@goat2/contracts";
import { AsyncResult, Atom } from "effect/reactivity";
import { WorktreeCleanupPreviewPanel } from "../../components/settings/WorktreeCleanupPreviewPanel";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1Boundary } from "../V1Boundary";

export interface CleanupFeed {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  /** The host's latest cleanup run (lane WC); absent from a host that does not send it. */
  readonly run?: CleanupRunProgress | null;
}
/** The part of the host's StorageCleanupRun the panel shows. */
export interface CleanupRunProgress {
  readonly runId: string;
  readonly state: string;
  readonly checked: number;
  readonly total: number;
}
export interface CleanupPort {
  /** The host's storage cleanup feed (C5-37): ready once the host serves it. */
  readonly watch: (cb: (feed: CleanupFeed) => void) => () => void;
  readonly respond: (input: { previewId: string; response: "seen" | "confirm" }) => Promise<void>;
}
let settingsWrite: ((patch: typeof StorageCleanupSettingsPatch.Type) => Promise<void>) | null = null;
export function installStorageCleanupSettingsWrite(write: typeof settingsWrite) { settingsWrite = write; }
export function writeStorageCleanupSettings(patch: typeof StorageCleanupSettingsPatch.Type): Promise<void> {
  if (!settingsWrite) throw new Error("GOAT is not connected to its host yet.");
  return settingsWrite(patch);
}
const NO_FEED: CleanupFeed = { ready: false, report: null };
// Previews whose "Clean up now" is running here: the answer comes once the whole run is done. Kept outside the panel so
// leaving and reopening Settings still shows the run and still offers no second one. A run the host reports as running
// (lane WC: from any client, the schedule, or before a reload) counts too.
// Each confirm owns its entry: a request from a replaced client that answers late does not clear a newer one.
const confirming = new Map<string, symbol>();
let port: CleanupPort | null = null;
let feed: CleanupFeed = NO_FEED;
let stopFeed = () => {};
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
export function installCleanupPort(next: CleanupPort | null) {
  // A replaced or closed client may never answer a pending confirm; the new port starts with nothing running.
  confirming.clear();
  stopFeed();
  stopFeed = () => {};
  port = next;
  feed = NO_FEED;
  if (next) stopFeed = next.watch((state) => { feed = state; notify(); });
  notify();
}
export function currentCleanupPort(): CleanupPort {
  if (!port || !feed.ready) throw new Error("Worktree cleanup is not available on this host.");
  return port;
}
export const cleanupReadyAtom = Atom.make((get) => {
  const refresh = () => get.setSelf(feed.ready);
  listeners.add(refresh);
  get.addFinalizer(() => listeners.delete(refresh));
  return feed.ready;
});
export const cleanupConfirmingAtom = Atom.family((previewId: string) => Atom.make((get) => {
  const busy = () => confirming.has(previewId) || feed.run?.state === "running";
  const refresh = () => get.setSelf(busy());
  listeners.add(refresh);
  get.addFinalizer(() => listeners.delete(refresh));
  return busy();
}));
/** The host's cleanup run while it is running (its progress), else null. */
export const cleanupRunAtom = Atom.make((get): CleanupRunProgress | null => {
  const running = () => (feed.run?.state === "running" ? feed.run : null);
  const refresh = () => get.setSelf(running());
  listeners.add(refresh);
  get.addFinalizer(() => listeners.delete(refresh));
  return running();
});
export async function respondToCleanupPreview(input: { previewId: string; response: "seen" | "confirm" }): Promise<void> {
  const current = currentCleanupPort();
  if (input.response !== "confirm") return current.respond(input);
  if (confirming.has(input.previewId)) return;
  const attempt = Symbol(input.previewId);
  confirming.set(input.previewId, attempt);
  notify();
  try {
    await current.respond(input);
  } finally {
    if (confirming.get(input.previewId) === attempt) {
      confirming.delete(input.previewId);
      notify();
    }
  }
}
export const cleanupReportAtom = Atom.make((get): AsyncResult.AsyncResult<StorageCleanupReport | null, Error> => {
  const refresh = () => get.setSelf(AsyncResult.success(feed.report));
  listeners.add(refresh);
  get.addFinalizer(() => listeners.delete(refresh));
  return AsyncResult.success(feed.report);
});

/** The host's preview, presented by the lifted v1 panel. */
export function Goat2WorktreeCleanupPreviewPanel() {
  const ready = useAtomValue(cleanupReadyAtom);
  const report = useAtomValue(cleanupReportAtom);
  const preview = report._tag === "Success" ? report.value?.worktreePreview : null;
  if (!ready || !preview) return null;
  return <V1Boundary><WorktreeCleanupPreviewPanel environmentId={GOAT2_ENVIRONMENT_ID} preview={preview} /></V1Boundary>;
}
