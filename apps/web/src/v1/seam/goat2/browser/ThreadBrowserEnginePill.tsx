// GOAT 2 (Browser 4.1 P3-11): the browser engine pill bound to what the host reports. The host writes the
// engine every goat_screen_run cell used (and why) on the cell's screen_cell row (TurnItemBody.screenCell
// engine + engineChoice); the pill shows the thread's latest one. A thread whose cells never used a tab
// shows GOAT browser, the engine the panel itself draws.
import { isKnownTurnItem, type BrowserEngine, type EngineChoice } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";

import { useOptionalHostClient } from "../../../../host/HostProvider";
import type { LogLine } from "../../../../host/wire.ts";
import { BrowserEnginePill, type BrowserEnginePillProps } from "./BrowserEnginePill";

/** The engine behind a thread's latest browser cell, with the host's reason and attempts when recorded. */
export interface ThreadBrowserEngine {
  readonly engine: BrowserEngine;
  readonly choice: EngineChoice | null;
}

const latestByLines = new WeakMap<ReadonlyArray<LogLine>, ThreadBrowserEngine | null>();

/** The latest finished screen cell that used a browser tab; null when none did. Cached per log snapshot. */
export function latestThreadBrowserEngine(lines: ReadonlyArray<LogLine>): ThreadBrowserEngine | null {
  const cached = latestByLines.get(lines);
  if (cached !== undefined) return cached;
  let found: ThreadBrowserEngine | null = null;
  for (let index = lines.length - 1; index >= 0 && found === null; index -= 1) {
    const line = lines[index];
    if (line?.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "screen_cell" || !item.engine) continue;
    found = { engine: item.engine, choice: item.engineChoice ?? null };
  }
  latestByLines.set(lines, found);
  return found;
}

const noSubscribe = () => () => undefined;

/** The host-reported engine of a GOAT 2 thread (its host thread id); null while none is known. */
export function useThreadBrowserEngine(threadId: string | null | undefined): ThreadBrowserEngine | null {
  const client = useOptionalHostClient();
  const readable =
    client !== null && Boolean(threadId) && typeof client.subscribe === "function" && typeof client.getSnapshot === "function";
  return useSyncExternalStore(
    readable ? client.subscribe : noSubscribe,
    () => {
      if (!readable || !threadId) return null;
      const lines = client.getSnapshot().state.threads[threadId]?.lines;
      return lines ? latestThreadBrowserEngine(lines) : null;
    },
    () => null,
  );
}

export type ThreadBrowserEnginePillProps = Omit<BrowserEnginePillProps, "engine" | "choice"> & {
  /** The GOAT 2 host thread whose engine to show; null shows GOAT browser. */
  readonly threadId: string | null | undefined;
};

/** BrowserEnginePill showing the engine and choice the host reported for the thread. */
export function ThreadBrowserEnginePill({ threadId, ...pill }: ThreadBrowserEnginePillProps) {
  const reported = useThreadBrowserEngine(threadId);
  return <BrowserEnginePill {...pill} engine={reported?.engine ?? "builtin"} choice={reported?.choice ?? null} />;
}

