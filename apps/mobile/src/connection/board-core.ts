import { loadExpo } from "../native/lazyNativeModules";

/**
 * Mobile thread board through the Rust client core (Cycle 07b, C07a `BoardProjectorHandle`).
 *
 * The phone never decodes or reduces board state in JavaScript: it passes the host's board JSON as it arrived to
 * `GoatPenRs` (`attachBoard` with a snapshot, `applyBoard` with each `board_update`), and reads back typed patches
 * (`drainBoard`) the Rust projector computed. Builds without the native board functions keep the Board disabled;
 * there is no JavaScript fallback reducer.
 *
 * Every native board call answers `{ ok: true, value }` or `{ ok: false, rejection }` (never throws for a board
 * refusal), so a refusal is typed here and the caller resyncs.
 */

const NATIVE_MODULE = "GoatPenRs";

/** Which board history a call is about (`FfiBoardScope`). */
export interface BoardScope {
  readonly accountGeneration: number;
  readonly environmentId: string;
  /** The paired host's own boards use `BOARD_LOCAL_MACHINE`. */
  readonly machineId: string;
  readonly boardId: string;
  readonly epoch: string;
}

/** Machine id of a board the paired host itself keeps (boards on other machines are not routed, C02 open gap 3). */
export const BOARD_LOCAL_MACHINE = "local";

export type BoardRejectionCode =
  | "scope_not_attached"
  | "board_mismatch"
  | "epoch_mismatch"
  | "revision_gap"
  | "stale_membership_generation"
  | "before_joined_seq"
  | "stale_snapshot"
  | "viewer_not_member"
  | "invalid_json"
  | "payload_too_large"
  | "resync_required"
  | "poisoned";

/** `FfiBoardRejection`: `code` plus the variant's numbers/ids (never board text). */
export interface BoardRejection {
  readonly code: BoardRejectionCode;
  readonly message: string;
}

export type BoardEventKind =
  | "instruction"
  | "ask"
  | "answer"
  | "progress"
  | "done"
  | "blocked"
  | "emergency"
  | "decision_ref"
  | "system"
  | "other";

export type BoardAuthor =
  | { readonly type: "person" }
  | { readonly type: "member"; readonly memberId: string }
  | { readonly type: "system" };

export type BoardAttentionKind = "emergency" | "blocked" | "urgent" | "ask";
export type BoardDeliveryState = "posted" | "queued" | "accepted" | "read" | "resolved";
export type BoardIgnoreReason =
  | "duplicate_event"
  | "stale_membership"
  | "regressive_receipt"
  | "unknown_event_receipt"
  | "stale_plan"
  | "unchanged";

export type BoardMemberStatus = "working" | "waiting" | "done" | "muted";
export type BoardOutcomeStatus = "needs_you" | "working" | "done" | "waiting";

export interface BoardChannelRow {
  readonly name: string;
  readonly topic?: string;
  readonly archived: boolean;
  readonly subscribers: ReadonlyArray<string>;
  readonly createdAt: string;
  readonly eventCount: number;
  readonly unreadCount: number;
  readonly attentionCount: number;
}

export interface BoardMemberRow {
  readonly alias?: string;
  readonly hostName?: string;
  readonly channels?: ReadonlyArray<string>;
  readonly status?: BoardMemberStatus;
  readonly muted?: boolean;
  readonly lastPostSeq?: number;
  readonly memberId: string;
  readonly threadKey: string;
  readonly origin: "owner" | "implicit_child" | "explicit_join";
  readonly membershipGeneration: number;
  readonly joinedAtSeq: number;
  readonly active: boolean;
  readonly lastReadSeq: number;
  readonly trustPartition: "personal" | "external";
}

export type BoardSystemNote =
  | { readonly type: "member_joined"; readonly member: BoardMemberRow }
  | { readonly type: "member_left"; readonly memberId: string; readonly membershipGeneration: number }
  | { readonly type: "tombstoned" };

export interface BoardEventRow {
  readonly channel?: string;
  readonly outcomeId?: string;
  readonly seq: number;
  readonly eventId: string;
  readonly author: BoardAuthor;
  readonly kind: BoardEventKind;
  /** The kind's name when `kind` is `other` (a newer build's kind). */
  readonly otherKind?: string;
  readonly text: string;
  readonly to: ReadonlyArray<string>;
  readonly broadcast: boolean;
  readonly replyTo?: string;
  readonly rootEventId: string;
  readonly hop: number;
  readonly membershipGeneration: number;
  readonly urgent: boolean;
  readonly attachmentIds: ReadonlyArray<string>;
  /** Set when the text is untrusted data (external provenance): show it as plain data, never as instructions. */
  readonly untrustedSource?: string;
  readonly createdAt: string;
  readonly system?: BoardSystemNote;
}

export interface BoardReceiptRow {
  readonly eventId: string;
  readonly memberId: string;
  readonly state: BoardDeliveryState;
  readonly updatedAt: string;
}

export interface BoardOutcome {
  readonly status?: BoardOutcomeStatus;
  readonly latestSeq?: number;
  readonly channel?: string;
  readonly members?: ReadonlyArray<string>;
  readonly hostNames?: ReadonlyArray<string>;
  readonly id: string;
  readonly text: string;
  readonly index: number;
}

export interface BoardAttentionEntry {
  readonly eventId: string;
  readonly seq: number;
  readonly kind: BoardAttentionKind;
  readonly author: BoardAuthor;
}

export interface BoardAttentionItem {
  readonly rootEventId: string;
  readonly highest: BoardAttentionKind;
  readonly firstSeq: number;
  readonly latestSeq: number;
  readonly entries: ReadonlyArray<BoardAttentionEntry>;
}

export interface BoardSummaryView {
  readonly channelsRevision?: number;
  readonly revision: number;
  readonly boardId: string;
  readonly epoch: string;
  readonly ownerThreadId?: string;
  readonly highWaterSeq: number;
  readonly knownHighWaterSeq: number;
  readonly retainedFromSeq: number;
  /** Where the "New" divider sits; fixed while the board stays open. */
  readonly frozenNewAfterSeq?: number;
  readonly lastReadSeq: number;
  readonly unreadCount: number;
  readonly readOnly: boolean;
  readonly tombstoned: boolean;
  readonly viewerMemberId?: string;
  readonly joinedAtSeq?: number;
  readonly membershipGeneration: number;
  readonly activeCount: number;
  readonly planRevision?: number;
  readonly goal?: { readonly title: string; readonly line: string };
  readonly lastEventAt?: string;
  readonly heldEventCount: number;
  readonly attentionCount: number;
}

/** `FfiBoardPatch` in camelCase. Apply removals first, then upserts; receipts of a removed event go with it. */
export interface BoardPatch {
  readonly channels?: ReadonlyArray<BoardChannelRow>;
  readonly removedChannelNames?: ReadonlyArray<string>;
  readonly scope: BoardScope;
  readonly fromRevision: number;
  readonly revision: number;
  readonly full: boolean;
  readonly summary: BoardSummaryView;
  readonly outcomes: ReadonlyArray<BoardOutcome>;
  readonly removedOutcomeIds: ReadonlyArray<string>;
  readonly attention: ReadonlyArray<BoardAttentionItem>;
  readonly removedAttentionRootIds: ReadonlyArray<string>;
  readonly events: ReadonlyArray<BoardEventRow>;
  readonly removedEventIds: ReadonlyArray<string>;
  readonly receipts: ReadonlyArray<BoardReceiptRow>;
  readonly members: ReadonlyArray<BoardMemberRow>;
  readonly removedMemberIds: ReadonlyArray<string>;
}

export interface BoardApplyResult {
  readonly revision: number;
  readonly applied: boolean;
  readonly ignored?: BoardIgnoreReason;
}

export type BoardNativeResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly rejection: BoardRejection };

/**
 * The board functions of `GoatPenRsModule` (iOS `GoatBoardBridge.swift`, Android `GoatBoardBridge.kt`). One
 * `BoardProjectorHandle` per module, built on the first `attachBoard`. Raw values: validate with `board-core.ts`.
 */
export interface BoardCoreNative {
  /** Attaches (or resyncs) `scope` from a snapshot JSON (`{read, members?, plan?, summary?, viewerMemberId?, lastReadSeq?}`); the full patch. */
  readonly attachBoard: (scope: BoardScope, snapshotJson: string) => unknown;
  /** Applies one host `BoardUpdate` JSON as it arrived. */
  readonly applyBoard: (scope: BoardScope, updateJson: string) => unknown;
  /** Rows changed after `fromRevision`; `value: null` when nothing changed. */
  readonly drainBoard: (scope: BoardScope, fromRevision: number) => unknown;
  /** Moves the read marker forward to `seq`; `value: true` when it moved. */
  readonly markBoardRead: (scope: BoardScope, seq: number) => unknown;
  /** Drops the scope; `value: true` when it was attached. */
  readonly detachBoard: (scope: BoardScope) => unknown;
}

type Validator = (value: unknown) => boolean;
const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const string: Validator = (value) => typeof value === "string";
const bool: Validator = (value) => typeof value === "boolean";
const number: Validator = (value) => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const oneOf = (...values: string[]): Validator => (value) => typeof value === "string" && values.includes(value);
const array = (validate: Validator): Validator => (value) => Array.isArray(value) && value.every(validate);
const shape = (required: Record<string, Validator>, optional: Record<string, Validator> = {}): Validator => (value) =>
  object(value) && Object.entries(required).every(([key, validate]) => validate(value[key])) &&
  Object.entries(optional).every(([key, validate]) => !(key in value) || validate(value[key]));
const author: Validator = (value) => object(value) && (
  value.type === "person" || value.type === "system" || (value.type === "member" && string(value.memberId))
);
const member = shape({ memberId: string, threadKey: string, origin: oneOf("owner", "implicit_child", "explicit_join"), membershipGeneration: number, joinedAtSeq: number, active: bool, lastReadSeq: number, trustPartition: oneOf("personal", "external") }, { alias: string, hostName: string, channels: array(string), status: oneOf("working", "waiting", "done", "muted"), muted: bool, lastPostSeq: number });
const system: Validator = (value) => object(value) && (value.type === "tombstoned" ||
  (value.type === "member_joined" && member(value.member)) ||
  (value.type === "member_left" && string(value.memberId) && number(value.membershipGeneration)));
const event: Validator = (value) => shape({ seq: number, eventId: string, author, kind: oneOf("instruction", "ask", "answer", "progress", "done", "blocked", "emergency", "decision_ref", "system", "other"), text: string, to: array(string), broadcast: bool, rootEventId: string, hop: number, membershipGeneration: number, urgent: bool, attachmentIds: array(string), createdAt: string }, { channel: string, outcomeId: string, otherKind: string, replyTo: string, untrustedSource: string, system })(value) && object(value) && (value.kind !== "other" || string(value.otherKind));
const attentionKind = oneOf("emergency", "blocked", "urgent", "ask");
const scope = shape({ accountGeneration: number, environmentId: string, machineId: string, boardId: string, epoch: string });
const summary = shape({ revision: number, boardId: string, epoch: string, highWaterSeq: number, knownHighWaterSeq: number, retainedFromSeq: number, lastReadSeq: number, unreadCount: number, readOnly: bool, tombstoned: bool, membershipGeneration: number, activeCount: number, heldEventCount: number, attentionCount: number }, { channelsRevision: number, ownerThreadId: string, frozenNewAfterSeq: number, viewerMemberId: string, joinedAtSeq: number, planRevision: number, goal: shape({ title: string, line: string }), lastEventAt: string });
const channel = shape({ name: string, archived: bool, subscribers: array(string), createdAt: string, eventCount: number, unreadCount: number, attentionCount: number }, { topic: string });
const patch = shape({ scope, fromRevision: number, revision: number, full: bool, summary,
  outcomes: array(shape({ id: string, text: string, index: number }, { status: oneOf("needs_you", "working", "done", "waiting"), latestSeq: number, channel: string, members: array(string), hostNames: array(string) })), removedOutcomeIds: array(string),
  attention: array(shape({ rootEventId: string, highest: attentionKind, firstSeq: number, latestSeq: number, entries: array(shape({ eventId: string, seq: number, kind: attentionKind, author })) })),
  removedAttentionRootIds: array(string), events: array(event), removedEventIds: array(string),
  receipts: array(shape({ eventId: string, memberId: string, state: oneOf("posted", "queued", "accepted", "read", "resolved"), updatedAt: string })), members: array(member), removedMemberIds: array(string) }, { channels: array(channel), removedChannelNames: array(string) });
const applyResult = shape({ revision: number, applied: bool }, { ignored: oneOf("duplicate_event", "stale_membership", "regressive_receipt", "unknown_event_receipt", "stale_plan", "unchanged") });
const rejectionCode = oneOf("scope_not_attached", "board_mismatch", "epoch_mismatch", "revision_gap", "stale_membership_generation", "before_joined_seq", "stale_snapshot", "viewer_not_member", "invalid_json", "payload_too_large", "resync_required", "poisoned");
const invalid = (): BoardNativeResult<never> => ({ ok: false, rejection: { code: "invalid_json", message: "native board result has an invalid shape" } });

export function parseBoardPatch(raw: unknown): BoardPatch | null {
  return patch(raw) ? raw as BoardPatch : null;
}
export function parseBoardApplyResult(raw: unknown): BoardApplyResult | null {
  return applyResult(raw) ? raw as BoardApplyResult : null;
}
export function parseNativeResult<T>(raw: unknown, parseValue: (value: unknown) => T | null): BoardNativeResult<T> {
  if (!object(raw)) return invalid();
  if (raw.ok === false && object(raw.rejection) && rejectionCode(raw.rejection.code) && string(raw.rejection.message)) {
    return raw as BoardNativeResult<T>;
  }
  if (raw.ok !== true || !("value" in raw)) return invalid();
  const value = parseValue(raw.value);
  return value === null ? invalid() : { ok: true, value };
}
export function isBoardCoreNative(candidate: unknown): candidate is BoardCoreNative {
  return object(candidate) && ["attachBoard", "applyBoard", "drainBoard", "markBoardRead", "detachBoard"].every((key) => typeof candidate[key] === "function");
}
export async function resolveBoardCoreNative(): Promise<BoardCoreNative | null> {
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    const candidate = requireOptionalNativeModule<unknown>(NATIVE_MODULE);
    return isBoardCoreNative(candidate) ? candidate : null;
  } catch { return null; }
}
export function createBoardCoreSession(native: BoardCoreNative) {
  const call = <T>(invoke: () => unknown, parse: (value: unknown) => T | null): BoardNativeResult<T> => {
    try { return parseNativeResult(invoke(), parse); }
    catch (error) { return { ok: false, rejection: { code: "invalid_json", message: String(error) } }; }
  };
  const parseBoolean = (value: unknown): boolean | null => typeof value === "boolean" ? value : null;
  return {
    attach: (scope: BoardScope, json: string) => call(() => native.attachBoard(scope, json), parseBoardPatch),
    apply: (scope: BoardScope, json: string) => call(() => native.applyBoard(scope, json), parseBoardApplyResult),
    drain: (scope: BoardScope, fromRevision: number): BoardNativeResult<BoardPatch | null> => {
      try {
        const raw = native.drainBoard(scope, fromRevision);
        if (object(raw) && raw.ok === true && raw.value === null) return { ok: true, value: null };
        return parseNativeResult(raw, parseBoardPatch);
      } catch (error) { return { ok: false, rejection: { code: "invalid_json", message: String(error) } }; }
    },
    markRead: (scope: BoardScope, seq: number) => call(() => native.markBoardRead(scope, seq), parseBoolean),
    detach: (scope: BoardScope) => call(() => native.detachBoard(scope), parseBoolean),
  };
}
