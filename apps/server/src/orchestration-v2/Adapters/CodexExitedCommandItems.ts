import type * as CodexAppServer from "effect-codex-app-server/client";
import * as Effect from "effect/Effect";

import {
  decodeCodexBackgroundTerminalTerminateResponse,
  decodeCodexBackgroundTerminalsListResponse,
  type CodexBackgroundTerminalsListPage,
} from "./CodexBackgroundTerminalSchemas.ts";
import { toProtocolError } from "./CodexProtocolError.ts";

export interface TrackedProcessCommandItem {
  readonly id: string;
  readonly processId?: string;
}

export const terminateCodexBackgroundTerminal = Effect.fn(
  "CodexAdapterV2.terminateBackgroundTerminal",
)(function* (
  client: CodexAppServer.CodexAppServerClient["Service"],
  nativeThreadId: string,
  processId: string,
) {
  const response = yield* client.raw
    .request("thread/backgroundTerminals/terminate", {
      threadId: nativeThreadId,
      processId,
    })
    .pipe(
      Effect.catchTags({
        CodexAppServerProcessExitedError: () => Effect.succeed({ terminated: true }),
        CodexAppServerInputStreamEndedError: () => Effect.succeed({ terminated: true }),
        // Unloading kills terminals, so "thread not found" means nothing remains to stop.
        CodexAppServerRequestError: (error) =>
          error.code === -32600 && error.errorMessage.startsWith("thread not found:")
            ? Effect.succeed({ terminated: true })
            : Effect.fail(error),
      }),
    );
  const result = yield* decodeCodexBackgroundTerminalTerminateResponse(response);
  if (result.terminated) return;
  let cursor: string | null = null;
  while (true) {
    const listResponse: unknown = yield* client.raw.request("thread/backgroundTerminals/list", {
      threadId: nativeThreadId,
      ...(cursor === null ? {} : { cursor }),
    });
    const page: CodexBackgroundTerminalsListPage =
      yield* decodeCodexBackgroundTerminalsListResponse(listResponse);
    if (page.data.some((terminal) => terminal.processId === processId)) {
      return yield* toProtocolError(
        `Codex background terminal ${processId} remained active after termination.`,
      );
    }
    if (page.nextCursor == null) return;
    cursor = page.nextCursor;
  }
}, Effect.timeout("10 seconds"));

type TerminalPageEntry = CodexBackgroundTerminalsListPage["data"][number];
type TerminalRequest<E> = (
  method: string,
  params: Record<string, unknown>,
) => Effect.Effect<unknown, E>;

const scanCodexBackgroundTerminals = Effect.fn("CodexAdapterV2.scanBackgroundTerminals")(function* <
  E,
>(request: TerminalRequest<E>, threadId: string, visit: (terminal: TerminalPageEntry) => void) {
  const seen = new Set<string>();
  let cursor: string | null | undefined;
  while (true) {
    const response = yield* request("thread/backgroundTerminals/list", {
      threadId,
      ...(cursor ? { cursor } : {}),
    });
    const page = yield* decodeCodexBackgroundTerminalsListResponse(response);
    for (const terminal of page.data) visit(terminal);
    cursor = page.nextCursor;
    if (cursor == null) return;
    if (seen.has(cursor))
      return yield* toProtocolError("Codex returned a repeated terminal list cursor.");
    seen.add(cursor);
  }
});

export const listCodexBackgroundTerminalProcessIds = Effect.fn(
  "CodexAdapterV2.listBackgroundTerminalProcessIds",
)(function* <E>(request: TerminalRequest<E>, threadId: string) {
  const ids = new Set<string>();
  yield* scanCodexBackgroundTerminals(request, threadId, (terminal) => ids.add(terminal.processId));
  return ids;
});

// Keep verified item/process pairs for this interrupt even if turn/completed arrives first.
export function makeCodexStopTerminalLookup<E>(request: TerminalRequest<E>) {
  const byThread = new Map<string, Map<string, string | undefined>>();
  return Effect.fn("CodexAdapterV2.stopTerminalLookup")(function* (
    threadId: string,
    items: Iterable<TrackedProcessCommandItem>,
  ) {
    const tracked = byThread.get(threadId) ?? new Map<string, string | undefined>();
    byThread.set(threadId, tracked);
    for (const item of items) {
      if (item.processId !== undefined || !tracked.has(item.id))
        tracked.set(item.id, item.processId);
    }
    if ([...tracked.values()].includes(undefined)) {
      // Approval-gated commands can publish their process ID only in the terminal list.
      yield* scanCodexBackgroundTerminals(request, threadId, (terminal) => {
        if (terminal.itemId !== undefined && tracked.has(terminal.itemId)) {
          tracked.set(terminal.itemId, terminal.processId);
        }
      }).pipe(
        Effect.timeout("2 seconds"),
        Effect.catch(() =>
          Effect.logDebug("Could not resolve all Codex command process IDs before interrupt."),
        ),
      );
    }
    return new Set([...tracked.values()].filter((id) => id !== undefined));
  });
}

export function selectExitedCodexCommandItemIds(
  runningByTurn: ReadonlyMap<string, ReadonlyMap<string, TrackedProcessCommandItem>>,
  turnItems: ReadonlyMap<string, TrackedProcessCommandItem>,
  liveProcessIds: ReadonlySet<string>,
): ReadonlySet<string> {
  // A command whose process id Codex never sent may own any terminal no tracked command claims.
  const claimed = new Set<string>();
  for (const tracked of runningByTurn.values()) {
    for (const item of tracked.values()) {
      if (item.processId !== undefined) claimed.add(item.processId);
    }
  }
  const unclaimedLive = [...liveProcessIds].some((id) => !claimed.has(id));
  const exited = new Set<string>();
  for (const item of turnItems.values()) {
    if (item.processId === undefined ? !unclaimedLive : !liveProcessIds.has(item.processId)) {
      exited.add(item.id);
    }
  }
  return exited;
}

export function addUnknownOutcomeCommandItems(
  current: ReadonlyMap<string, Set<string>>,
  nativeTurnId: string,
  exited: ReadonlySet<string>,
): Map<string, Set<string>> {
  return new Map(current).set(
    nativeTurnId,
    new Set([...(current.get(nativeTurnId) ?? []), ...exited]),
  );
}

export function takeUnknownOutcomeCommandItem(
  current: Map<string, Set<string>>,
  nativeTurnId: string,
  itemId: string,
): readonly [boolean, Map<string, Set<string>>] {
  const items = current.get(nativeTurnId);
  if (items === undefined || !items.has(itemId)) {
    return [false, current] as const;
  }
  const remaining = new Set(items);
  remaining.delete(itemId);
  const updated = new Map(current);
  if (remaining.size === 0) updated.delete(nativeTurnId);
  else updated.set(nativeTurnId, remaining);
  return [true, updated] as const;
}
