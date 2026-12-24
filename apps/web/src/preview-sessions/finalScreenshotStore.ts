// The last picture of a computer-use run, fetched from this machine's host when the run ends. The host gives each one out
// once and forgets it after a minute; here they live in memory only, one per thread, together at most 16 MiB.
import { useSyncExternalStore } from "react";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { isDesktopComputerUseCursor } from "../host/agentCursor.ts";
import type { HostClient } from "../host/client.ts";

export const FINAL_SCREENSHOT_BYTES = 16 * 1024 * 1024;
/** The host takes the picture after the run ended, normally within a second. */
export const FINAL_SCREENSHOT_TRIES_MS = [400, 1_500, 4_000] as const;

export interface FinalScreenshot {
  readonly url: string;
  readonly bytes: number;
}

type FollowedClient = Pick<HostClient, "getSnapshot" | "subscribe" | "subscribeAgentCursor">;

export interface FinalScreenshotDeps {
  /** null: the host has no picture (yet). */
  readonly fetchPicture: (threadId: string) => Promise<Blob | null>;
  readonly createUrl: (blob: Blob) => string;
  readonly revokeUrl: (url: string) => void;
  readonly setTimer: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimer: (handle: unknown) => void;
  readonly maxBytes?: number;
}

export interface FinalScreenshotStore {
  /** Follows the client's runs while anything listens with it; null only listens. */
  subscribe(client: FollowedClient | null, listener: () => void): () => void;
  get(threadId: string): FinalScreenshot | null;
  dismiss(threadId: string): void;
  clear(): void;
}

export function createFinalScreenshotStore(deps: FinalScreenshotDeps): FinalScreenshotStore {
  const maxBytes = deps.maxBytes ?? FINAL_SCREENSHOT_BYTES;
  // Oldest first.
  const pictures = new Map<string, FinalScreenshot>();
  // The run of each thread that was seen using a desktop app.
  const usedDesktop = new Map<string, string>();
  const waiting = new Map<string, unknown>();
  const listeners = new Set<() => void>();
  const followed = new Map<FollowedClient, { holders: number; stop: () => void }>();

  const changed = () => {
    for (const listener of [...listeners]) listener();
  };
  const remove = (threadId: string): boolean => {
    const picture = pictures.get(threadId);
    if (picture === undefined) return false;
    pictures.delete(threadId);
    deps.revokeUrl(picture.url);
    return true;
  };
  const cancel = (threadId: string) => {
    const timer = waiting.get(threadId);
    waiting.delete(threadId);
    if (timer !== undefined) deps.clearTimer(timer);
  };
  const keep = (threadId: string, blob: Blob) => {
    remove(threadId);
    if (blob.size > 0 && blob.size <= maxBytes) {
      pictures.set(threadId, { url: deps.createUrl(blob), bytes: blob.size });
      let total = 0;
      for (const picture of pictures.values()) total += picture.bytes;
      for (const [oldest, picture] of [...pictures]) {
        if (total <= maxBytes) break;
        total -= picture.bytes;
        remove(oldest);
      }
    }
    changed();
  };
  const ask = (threadId: string, attempt: number) => {
    const delay = FINAL_SCREENSHOT_TRIES_MS[attempt];
    if (delay === undefined) {
      waiting.delete(threadId);
      return;
    }
    const timer = deps.setTimer(() => {
      void deps.fetchPicture(threadId).then(
        (blob) => {
          // A new run, a stop or a dismissal meanwhile: the picture is no longer wanted.
          if (waiting.get(threadId) !== timer) return;
          if (blob === null) {
            ask(threadId, attempt + 1);
            return;
          }
          waiting.delete(threadId);
          keep(threadId, blob);
        },
        () => {
          if (waiting.get(threadId) === timer) waiting.delete(threadId);
        },
      );
    }, delay);
    waiting.set(threadId, timer);
  };
  const clear = () => {
    for (const threadId of [...waiting.keys()]) cancel(threadId);
    usedDesktop.clear();
    let any = false;
    for (const threadId of [...pictures.keys()]) any = remove(threadId) || any;
    if (any) changed();
  };

  const follow = (client: FollowedClient) => {
    const onSnapshot = () => {
      const snapshot = client.getSnapshot();
      if (snapshot.computerUseState?.emergencyStopped === true) {
        clear();
        return;
      }
      const cards = snapshot.state.cards;
      for (const [threadId, runId] of [...usedDesktop]) {
        const running = cards[threadId]?.activeRunId ?? null;
        if (running === runId) continue;
        usedDesktop.delete(threadId);
        if (running === null && cards[threadId] !== undefined) ask(threadId, 0);
      }
      // A picture shows how the last run left things: the next run ends it.
      let any = false;
      for (const threadId of new Set([...pictures.keys(), ...waiting.keys()])) {
        const card = cards[threadId];
        if (card !== undefined && !card.activeRunId) continue;
        cancel(threadId);
        any = remove(threadId) || any;
      }
      if (any) changed();
    };
    const stops = [
      client.subscribeAgentCursor(({ threadId, snapshot: cursor }) => {
        const card = client.getSnapshot().state.cards[threadId];
        // A thread on another machine: its host has the picture, and this route does not reach it.
        if (!card || card.machine || card.activeRunId !== cursor.identity.runId) return;
        if (isDesktopComputerUseCursor(cursor)) usedDesktop.set(threadId, cursor.identity.runId);
      }),
      client.subscribe(onSnapshot),
    ];
    return () => {
      for (const stop of stops) stop();
    };
  };

  return {
    subscribe(client, listener) {
      listeners.add(listener);
      if (client === null) return () => { listeners.delete(listener); };
      const entry = followed.get(client) ?? { holders: 0, stop: follow(client) };
      entry.holders += 1;
      followed.set(client, entry);
      return () => {
        listeners.delete(listener);
        entry.holders -= 1;
        if (entry.holders > 0) return;
        entry.stop();
        followed.delete(client);
      };
    },
    get: (threadId) => pictures.get(threadId) ?? null,
    dismiss(threadId) {
      cancel(threadId);
      if (remove(threadId)) changed();
    },
    clear,
  };
}

export async function fetchFinalScreenshot(threadId: string): Promise<Blob | null> {
  const token = hostAuthToken();
  const answer = await fetch(`${hostHttpBase() ?? ""}/api/threads/${encodeURIComponent(threadId)}/computer-use/final-frame`, {
    headers: token ? { Authorization: `Bearer ${token}` } : {},
    credentials: "same-origin",
    cache: "no-store",
  });
  if (answer.status === 204) return null;
  if (!answer.ok) throw new Error(`final screenshot: HTTP ${answer.status}`);
  const picture = await answer.blob();
  if (!picture.type.startsWith("image/")) throw new Error("final screenshot: not an image");
  return picture;
}

export const finalScreenshots = createFinalScreenshotStore({
  fetchPicture: fetchFinalScreenshot,
  createUrl: (blob) => URL.createObjectURL(blob),
  revokeUrl: (url) => URL.revokeObjectURL(url),
  setTimer: (callback, delayMs) => setTimeout(callback, delayMs),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
});

/** The card passes its client, so runs are followed while a thread is open; anything else passes null. */
export function useFinalScreenshot(client: HostClient | null, threadId: string): FinalScreenshot | null {
  return useSyncExternalStore(
    (listener) => finalScreenshots.subscribe(client, listener),
    () => finalScreenshots.get(threadId),
  );
}
