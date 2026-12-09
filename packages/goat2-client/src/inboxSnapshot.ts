// Split inbox snapshot reassembly (subscribe_inbox with acceptParts, C5-20 / C5-31) shared by Web
// (apps/web/src/host/client/frames.ts) and Mobile runtime (packages/v1/client-runtime/src/goat2/decisionMethod.ts and
// shellMethod.ts).
// The fold only decides; the caller owns the subscription, the stall timer and the resync backoff.
import type { DecisionItem, HostFrame } from "@goat2/contracts-rs";

/** At most this many parts in one split snapshot. */
export const MAX_INBOX_PARTS = 256;
/** At most this many items in one inbox list, whole or split. */
export const MAX_INBOX_ITEMS = 50_000;

export type InboxFrame = Extract<HostFrame, { type: "inbox" }>;

/** An open split snapshot. `items` grows in place as parts arrive, so a 50,000-item list is never copied per part. */
export interface InboxPartial {
  readonly snapshotId: string;
  readonly nextIndex: number;
  readonly items: DecisionItem[];
}

export type InboxSnapshotStep =
  /** The list is whole: replace the shown list with `items` and drop any open snapshot. */
  | { readonly kind: "complete"; readonly items: ReadonlyArray<DecisionItem>; readonly unreadable?: InboxFrame["unreadable"] }
  /** More parts follow: keep `partial` (and re-arm the stall timer). */
  | { readonly kind: "partial"; readonly partial: InboxPartial }
  /** The feed cannot be trusted: drop the open snapshot and subscribe again. */
  | { readonly kind: "resync"; readonly reason: string };

const resync = (reason: string): InboxSnapshotStep => ({ kind: "resync", reason });

function complete(items: ReadonlyArray<DecisionItem>, frame: InboxFrame): InboxSnapshotStep {
  return frame.unreadable !== undefined ? { kind: "complete", items, unreadable: frame.unreadable } : { kind: "complete", items };
}

function validPart(frame: InboxFrame): boolean {
  const { part } = frame;
  return (
    !!part &&
    typeof part === "object" &&
    !Array.isArray(part) &&
    typeof part.snapshotId === "string" &&
    part.snapshotId.length > 0 &&
    typeof part.index === "number" &&
    Number.isSafeInteger(part.index) &&
    part.index >= 0 &&
    typeof part.last === "boolean" &&
    // Only a whole list or the last part may carry `unreadable`.
    (part.last || frame.unreadable === undefined)
  );
}

/**
 * Folds one `inbox` frame of the current subscription into the open split snapshot (`null` when none). A refused
 * frame never changes `partial`; an accepted middle part appends to `partial.items` and returns the next partial.
 */
export function foldInboxSnapshot(partial: InboxPartial | null, frame: InboxFrame): InboxSnapshotStep {
  if (!Array.isArray(frame.items)) return resync("Received malformed inbox frame: items must be an array.");
  if (frame.part === undefined) {
    if (partial !== null) return resync("Received whole inbox frame during an incomplete split snapshot.");
    if (frame.items.length > MAX_INBOX_ITEMS) return resync(`Inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
    return complete(frame.items, frame);
  }
  if (!validPart(frame)) return resync("Received invalid split inbox part metadata.");
  const part = frame.part;
  if (part.index >= MAX_INBOX_PARTS) return resync(`Split inbox snapshot exceeded part cap (${MAX_INBOX_PARTS}).`);
  if (partial === null) {
    if (part.index !== 0) return resync(`Expected first inbox part index 0, received ${part.index}.`);
    if (frame.items.length > MAX_INBOX_ITEMS) return resync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
    if (part.last) return complete(frame.items, frame);
    const items: DecisionItem[] = [];
    for (const item of frame.items) items.push(item);
    return { kind: "partial", partial: { snapshotId: part.snapshotId, nextIndex: 1, items } };
  }
  if (part.snapshotId !== partial.snapshotId || part.index !== partial.nextIndex) {
    return resync(`Out-of-order inbox part ${part.snapshotId}#${part.index}.`);
  }
  if (partial.items.length + frame.items.length > MAX_INBOX_ITEMS) {
    return resync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
  }
  // Push one by one: spreading 50,000 items into push() overflows the stack.
  for (const item of frame.items) partial.items.push(item);
  if (part.last) return complete(partial.items, frame);
  return { kind: "partial", partial: { snapshotId: partial.snapshotId, nextIndex: partial.nextIndex + 1, items: partial.items } };
}
