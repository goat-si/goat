// Thread board source (Cycle 06): the narrow slice of HostClient the board UI uses (board_ws/1), so the store and its tests
// run against a plain object. Answers are command_result frames; these helpers unwrap value.boardAction by its tag.
import type {
  MachineRef,
  BoardErrorBody,
  BoardEpoch,
  BoardSubscription,
  BoardUpdate,
  BoardWsAction,
  BoardWsActionResult,
} from "@goat2/contracts-rs";
import type { CommandResult } from "@goat2/client";

export interface BoardSource {
  readonly subscribeBoard: (boardId: string, onUpdate: (update: BoardUpdate) => void, cursor?: { readonly afterSeq?: number; readonly epoch?: BoardEpoch; readonly v2?: boolean }, machine?: MachineRef) => { readonly answer: Promise<CommandResult>; readonly close: () => void };
  readonly boardAction: (action: BoardWsAction, machine?: MachineRef) => Promise<CommandResult>;
  readonly watchHostStatus?: ((cb: (status: { readonly boardWs?: boolean; readonly boardWsV2?: boolean; readonly boardResolve?: boolean; readonly remoteBoard?: boolean } | null) => void) => () => void) | undefined;
  /** Connection changes (open, closed, reconnecting). */
  readonly subscribeConnection?: ((cb: () => void) => () => void) | undefined;
  readonly getSnapshot?: (() => { readonly connection?: string | undefined }) | undefined;
}

/** Bind every watch, read and mutation to the same owning machine, including retries. */
export function boardSourceFor(source: BoardSource, machine?: MachineRef | null): BoardSource {
  if (!machine) return source;
  // A reconnect opens the socket before the new host advertises forwarding. A board can still be
  // retained by the previous screen's release grace, so resume it only after that status arrives.
  let forwarding = true;
  const watch = source.watchHostStatus?.bind(source);
  return {
    subscribeBoard: (id, receive, cursor) => source.subscribeBoard(id, receive, cursor, machine),
    boardAction: action => source.boardAction(action, machine),
    watchHostStatus: watch,
    subscribeConnection: watch ? notify => {
      const stop = watch(status => {
        forwarding = status?.boardWs === true && status.remoteBoard === true;
        notify();
      });
      return () => { stop(); forwarding = true; };
    } : source.subscribeConnection?.bind(source),
    getSnapshot: () => forwarding ? source.getSnapshot?.() ?? {} : { connection: "closed" },
  };
}

/** Whether a client can serve board calls at all (an older client or a test double may not). */
export function isBoardSource(client: unknown): client is BoardSource {
  const candidate = client as Partial<BoardSource> | null;
  return typeof candidate?.subscribeBoard === "function" && typeof candidate.boardAction === "function";
}

export function connectionOpen(source: BoardSource): boolean {
  const connection = source.getSnapshot?.().connection;
  return connection === undefined || connection === "open";
}

/** A refused board call: the board error code (command_result error.reason) and its body when the host sent one. */
export interface BoardFailure {
  readonly code: string;
  readonly message: string;
  readonly body: BoardErrorBody | null;
}

export type BoardAnswer<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly failure: BoardFailure };

function failureOf(result: CommandResult): BoardFailure {
  const details = result.error?.details;
  const body = details !== null && typeof details === "object" && !Array.isArray(details) && typeof (details as { code?: unknown }).code === "string"
    ? (details as unknown as BoardErrorBody)
    : null;
  return { code: result.error?.reason ?? body?.code ?? "io", message: result.error?.message ?? "", body };
}

type ActionTag = BoardWsActionResult["action"];
export type ActionResultOf<T extends ActionTag> = Extract<BoardWsActionResult, { action: T }>;

/** Run one board action and unwrap its tagged answer; a missing or mistagged value is an io failure. */
export async function runBoardAction<T extends ActionTag>(source: BoardSource, action: Extract<BoardWsAction, { action: T }>): Promise<BoardAnswer<ActionResultOf<T>>> {
  let result: CommandResult;
  try {
    result = await source.boardAction(action);
  } catch (error) {
    return { ok: false, failure: { code: "io", message: error instanceof Error ? error.message : String(error), body: null } };
  }
  if (!result.ok) return { ok: false, failure: failureOf(result) };
  const value = result.value?.boardAction;
  if (!value || value.action !== action.action) return { ok: false, failure: { code: "io", message: "unexpected board answer", body: null } };
  return { ok: true, value: value as ActionResultOf<T> };
}

/** Await a subscribe answer: the subscription, or the refusal. */
export async function subscriptionOf(answer: Promise<CommandResult>): Promise<BoardAnswer<BoardSubscription>> {
  let result: CommandResult;
  try {
    result = await answer;
  } catch (error) {
    return { ok: false, failure: { code: "io", message: error instanceof Error ? error.message : String(error), body: null } };
  }
  if (!result.ok) return { ok: false, failure: failureOf(result) };
  const value = result.value?.boardSubscription;
  return value ? { ok: true, value } : { ok: false, failure: { code: "io", message: "unexpected subscribe answer", body: null } };
}

/** A retry key unique per caller (BoardPostInput.clientRequestId). */
export function newClientRequestId(): string {
  const random = typeof crypto !== "undefined" && typeof crypto.randomUUID === "function" ? crypto.randomUUID() : Math.random().toString(36).slice(2) + Date.now().toString(36);
  return "board-" + random;
}

