// Reads a bot chat's whole log for the export (BotChatExportDialog.tsx). The pages go into this read's own list, never into
// the open chat: its scroll-back and folded turns stay as they are, and nothing that trims the chat trims this. Either the
// whole log is answered or an error is thrown, so a part of a chat is never taken for all of it.
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { LogLine } from "../host/wire.ts";

export type ChatHistoryClient = Pick<HostClient, "commandTimeoutMs" | "getSnapshot" | "readAgentHistoryPage" | "subscribe" | "watchThread">;

/** The most lines the host answers in one page. */
const PAGE_LINES = 256;

export type ChatHistoryFailure = "cancelled" | "disconnected" | "failed" | "timeout" | "unreachable";

export class ChatHistoryError extends Error {
  readonly reason: ChatHistoryFailure;
  constructor(reason: ChatHistoryFailure, message: string = reason) {
    super(message);
    this.name = "ChatHistoryError";
    this.reason = reason;
  }
}

interface Options {
  /** The machine a chat of another one lives on, for a chat whose card is not here yet. */
  readonly owner?: MachineRef | undefined;
  readonly signal?: AbortSignal | undefined;
  /** The number of lines read so far. */
  readonly onProgress?: ((lines: number) => void) | undefined;
}

/** Waits for `work` until the host's answer is overdue or the read is cancelled; `giveUp` runs in both cases. */
async function inTime<T>(work: Promise<T>, ms: number, signal: AbortSignal | undefined, giveUp: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  const ends = new Promise<never>((_, reject) => {
    const end = (reason: ChatHistoryFailure) => { reject(new ChatHistoryError(reason)); giveUp(); };
    timer = setTimeout(() => end("timeout"), ms);
    onAbort = () => end("cancelled");
    if (signal?.aborted) onAbort();
    else signal?.addEventListener("abort", onAbort, { once: true });
  });
  return Promise.race([work, ends]).finally(() => {
    clearTimeout(timer);
    if (onAbort) signal?.removeEventListener("abort", onAbort);
  });
}

/** The chat's newest position once the host has caught its view up. A chat never opened has none until then, and after a
 * rewrite the view keeps the `stale` epoch until the host has sent it the new log. */
function newestPosition(client: ChatHistoryClient, chatKey: string, signal: AbortSignal | undefined, stale: string | null) {
  let stop = () => {};
  const position = new Promise<{ readonly epoch: string; readonly seq: number }>((resolve, reject) => {
    const look = () => {
      const { connection, state } = client.getSnapshot();
      const view = state.threads[chatKey];
      if (connection !== "open") reject(new ChatHistoryError("disconnected"));
      else if (view?.subscriptionError) reject(new ChatHistoryError(view.subscriptionErrorCode === "remote_unreachable" ? "unreachable" : "failed", view.subscriptionError));
      else if (view?.caughtUp && (stale === null || (view.cursor !== null && view.cursor.epoch !== stale))) {
        // The cursor stays where the view caught up; lines that came in live since then are only in the view.
        resolve({ epoch: view.cursor?.epoch ?? "", seq: Math.max(view.cursor?.seq ?? 0, view.lines.at(-1)?.seq ?? 0) });
      }
    };
    stop = client.subscribe(look);
    look();
  });
  return inTime(position, client.commandTimeoutMs, signal, () => {}).finally(() => stop());
}

async function readPages(client: ChatHistoryClient, chatKey: string, newest: { readonly epoch: string; readonly seq: number }, { signal, onProgress }: Options): Promise<LogLine[] | "rewritten"> {
  const lines = new Map<number, LogLine>();
  let before = newest.seq + 1;
  let limit = PAGE_LINES;
  while (before > 1) {
    let request;
    try {
      request = client.readAgentHistoryPage(chatKey, before, limit);
    } catch {
      // Nothing was asked: the link is down, or the chat's machine has not sent its card.
      throw new ChatHistoryError(client.getSnapshot().connection === "open" ? "unreachable" : "disconnected");
    }
    let page;
    try {
      page = await inTime(request.promise, client.commandTimeoutMs, signal, request.cancel);
    } catch (error) {
      if (error instanceof ChatHistoryError) throw error;
      if (client.getSnapshot().connection !== "open") throw new ChatHistoryError("disconnected");
      // The host refuses a page over its frame limit and does not say so in a way this client keeps: ask for less.
      if (limit === 1) throw new ChatHistoryError("failed", error instanceof Error ? error.message : undefined);
      limit = Math.ceil(limit / 2);
      continue;
    }
    if (signal?.aborted) throw new ChatHistoryError("cancelled");
    // An older host names no epoch.
    if (page.epoch !== undefined && newest.epoch !== "" && page.epoch !== newest.epoch) return "rewritten";
    const older = page.lines.filter((line) => line.seq < before);
    if (older.length === 0 && page.hasMore) throw new ChatHistoryError("failed");
    for (const line of older) lines.set(line.seq, line);
    onProgress?.(lines.size);
    if (!page.hasMore) break;
    before = older.reduce((min, line) => Math.min(min, line.seq), before);
  }
  return [...lines.values()].sort((a, b) => a.seq - b.seq);
}

/** Every line of the chat up to the newest one when the read starts. */
export async function readWholeChat(client: ChatHistoryClient, chatKey: string, options: Options = {}): Promise<LogLine[]> {
  const release = client.watchThread(chatKey, options.owner);
  try {
    // A log rewritten during the read is read again from its new end, once.
    let stale: string | null = null;
    for (let attempt = 0; attempt < 2; attempt++) {
      const newest = await newestPosition(client, chatKey, options.signal, stale);
      const lines = await readPages(client, chatKey, newest, options);
      if (lines !== "rewritten") return lines;
      stale = newest.epoch;
    }
    throw new ChatHistoryError("failed");
  } finally {
    release();
  }
}
