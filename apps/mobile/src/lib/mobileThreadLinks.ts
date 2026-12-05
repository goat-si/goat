import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type EnvironmentId, type ScopedThreadRef } from "@goat/contracts";
import { percentDecodedThreadLinkId } from "@goat/shared/threadLinks";

import {
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
} from "../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";

/** Where a `goat-thread://v1/<id>` link opens; `ambiguous` when two other machines hold the id (fail closed). */
export type MobileThreadLinkTarget =
  | {
      readonly kind: "thread";
      readonly ref: ScopedThreadRef;
      /** The phone holds the thread's shell. */
      readonly held: boolean;
      /** The other machine it runs on; null for the environment's own. */
      readonly machineNodeId: string | null;
    }
  | { readonly kind: "ambiguous" }
  | { readonly kind: "unplaced" };

/** Shown when a link names an id that two other machines hold: neither opens. */
export const THREAD_LINK_AMBIGUOUS = "More than one machine has a thread with this id.";
/** Shown when the turns that started or messaged a linked thread name a machine this app can't settle on. */
export const THREAD_LINK_UNPLACED = "This app can't tell which machine this thread runs on.";

/**
 * Where the turns of the feed place a thread: the id the environment holds it under, unresolved when they name a
 * machine this app does not know, a name two machines share, or two different machines (fail closed), null when none
 * names it.
 */
export type ThreadLinkPlacement =
  | { readonly kind: "placed"; readonly threadId: string }
  | { readonly kind: "unresolved" }
  | null;

const target = (ref: ScopedThreadRef, held: boolean): MobileThreadLinkTarget => ({
  kind: "thread",
  ref,
  held,
  machineNodeId: decodeRemoteMachineThreadId(ref.threadId)?.nodeId ?? null,
});

/**
 * Agents write a thread's own id in a link, but the phone holds a thread another machine relays under a machine-scoped
 * id (remoteThreadIdentity.ts), so GOAT 1's resolveThreadLinkRef (packages/v1/shared/src/threadLinks.ts) never finds
 * it. A link that already names a machine-scoped id opens that id. Otherwise, seen from the thread that holds the link
 * (`contextThreadId`), in order:
 * 1. the thread on the same other machine, when the link sits in a thread relayed from one (its children run there);
 * 2. the thread of the link's environment;
 * 3. the one held thread with that id on any environment or machine; two or more are ambiguous;
 * 4. the machine the turns that started or messaged it name (`placeTurnThread`); unsettled names open nothing;
 * 5. else the link's machine: the relaying machine of a relayed thread, or the environment's own.
 */
export function resolveMobileThreadLink(input: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly contextThreadId: string | null;
  readonly refs: ReadonlyArray<ScopedThreadRef>;
  readonly placeTurnThread?: (threadId: string) => ThreadLinkPlacement;
}): MobileThreadLinkTarget {
  const { environmentId, refs } = input;
  const decoded = percentDecodedThreadLinkId(input.threadId);
  const ids: ReadonlyArray<string> = decoded === null ? [input.threadId] : [input.threadId, decoded];
  const contextNodeId =
    input.contextThreadId === null
      ? null
      : (decodeRemoteMachineThreadId(input.contextThreadId)?.nodeId ?? null);
  const heldRef = (threadId: string) =>
    refs.find((ref) => ref.environmentId === environmentId && ref.threadId === threadId);

  for (const id of ids) {
    if (decodeRemoteMachineThreadId(id) === null) continue;
    const exact = refs.filter((ref) => ref.threadId === id);
    const held = heldRef(id) ?? (exact.length === 1 ? exact[0] : undefined);
    return target(held ?? scopeThreadRef(environmentId, ThreadId.make(id)), held !== undefined);
  }
  if (contextNodeId !== null) {
    for (const id of ids) {
      const sameMachine = heldRef(encodeRemoteMachineThreadId(contextNodeId, id));
      if (sameMachine) return target(sameMachine, true);
    }
  }
  for (const id of ids) {
    const own = heldRef(id);
    if (own) return target(own, true);
  }
  let ambiguous = false;
  for (const id of ids) {
    const matches = new Map<string, ScopedThreadRef>();
    for (const ref of refs) {
      if (ref.threadId === id || decodeRemoteMachineThreadId(ref.threadId)?.threadId === id)
        matches.set(`${ref.environmentId}\u0000${ref.threadId}`, ref);
    }
    const [only] = matches.values();
    if (matches.size === 1 && only !== undefined) return target(only, true);
    if (matches.size > 1) {
      ambiguous = true;
      break;
    }
  }
  let unplaced = false;
  for (const id of ids) {
    const placement = input.placeTurnThread?.(id) ?? null;
    if (placement === null) continue;
    if (placement.kind === "unresolved") {
      unplaced = true;
      continue;
    }
    const held = heldRef(placement.threadId);
    return target(
      held ?? scopeThreadRef(environmentId, ThreadId.make(placement.threadId)),
      held !== undefined,
    );
  }
  if (ambiguous) return { kind: "ambiguous" };
  if (unplaced) return { kind: "unplaced" };
  const fallback =
    contextNodeId === null ? input.threadId : encodeRemoteMachineThreadId(contextNodeId, input.threadId);
  return target(scopeThreadRef(environmentId, ThreadId.make(fallback)), false);
}
