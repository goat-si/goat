// Headless GOAT 2 bridge for v1's worktree cleanup feed, atoms, and commands.
// Kept separate from worktreeCleanup.tsx so entry modules (state/server.ts, surfaces.shell.ts) do not pull
// WorktreeCleanupPreviewPanel and Settings layout UI into the entry closure.
import type { StorageCleanupReport, StorageCleanupSettingsPatch } from "@goat2/contracts";
import { AsyncResult, Atom } from "effect/reactivity";

export interface CleanupFeed {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  /** The host's latest cleanup run (lane WC); absent from a host that does not send it. */
  readonly run?: CleanupRunProgress | null;
}
export interface CleanupRunProgress {
  readonly runId: string;
  readonly state: string;
  readonly checked: number;
  readonly total: number;
}
export interface CleanupPort {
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
// Track local confirmations and host runs across Settings remounts to prevent duplicate cleanup.
// A late reply from a replaced client must clear only its own request.
const confirming = new Map<string, symbol>();
let port: CleanupPort | null = null;
let feed: CleanupFeed = NO_FEED;
let generation = 0;
export function currentCleanupKey(previewId: string): string | null {
  const preview = feed.report?.worktreePreview;
  return feed.ready && preview?.id === previewId && preview.seenAt === null ? `cleanup:${generation}:${preview.id}` : null;
}
let stopFeed = () => {};
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
export function installCleanupPort(next: CleanupPort | null) {
  // A replaced or closed client may never answer a pending confirm; the new port starts with nothing running.
  const owner = ++generation;
  confirming.clear();
  stopFeed();
  stopFeed = () => {};
  port = next;
  feed = NO_FEED;
  if (next) stopFeed = next.watch((state) => {
    if (generation !== owner) return;
    feed = state;
    notify();
  });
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
export const cleanupRunAtom = Atom.make((get): CleanupRunProgress | null => {
  const running = () => (feed.run?.state === "running" ? feed.run : null);
  const refresh = () => get.setSelf(running());
  listeners.add(refresh);
  get.addFinalizer(() => listeners.delete(refresh));
  return running();
});
export async function respondToCleanupPreview(input: { previewId: string; response: "seen" | "confirm" }): Promise<void> {
  const current = currentCleanupPort();
  if (input.response === "seen") {
    if (!currentCleanupKey(input.previewId)) return;
    return current.respond(input);
  }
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
