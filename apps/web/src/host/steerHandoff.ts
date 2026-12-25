// A steer sent while a turn runs is written as input.accepted (queued, mode steer) and, a durable write later, as
// input.steering; the engine's answer (input.delivered) can take another moment. Between those lines the steer belongs
// in the timeline as the person's message with its small inline "Steer" marker, as GOAT 1 drew its optimistic steer
// (v1 useComposerSend.ts:1236-1238, UserMessageIntentMarker.tsx). Showing it in the queue banner for that moment drew
// a full-width "Queued ... Steer" panel over the composer for a frame or two (owner report 2026-12-04).
//
// A steer the host keeps queued instead (the run is stopping or waiting on a resend, or the steer was refused) gets no
// input.steering. It goes to the queue banner, where it can be edited or removed, once STEER_HANDOFF_GRACE_MS pass.
// Only a steer that arrives while the view watches gets the hand-off: one already queued when the view caught up, or
// one that was already in the banner (a queued message promoted to steer, a steer kept from an earlier run), stays in
// the banner until its input.steering line moves it.
import { useRef } from "react";
import { useNowAfter } from "../hooks/useDeadline.ts";
import { useRenderPhase } from "../lib/renderPhase.ts";
import type { QueuedInput } from "@goat2/contracts-rs";
import type { SteeringInput } from "./deriveThread.ts";

/** How long a just-accepted steer may wait for its input.steering line before it counts as queued. */
export const STEER_HANDOFF_GRACE_MS = 1500;

export interface SteerHandoff {
  /** What the queue banner shows: queued inputs minus steers still being handed to the run. */
  readonly queued: readonly QueuedInput[];
  /** Steers being handed to the run, drawn in the timeline with the inline Steer marker. */
  readonly steering: readonly SteeringInput[];
}

export interface SteerHandoffSeen {
  key: string | null;
  /** First time an "accepted" steer was seen live; null when it was already there before the view caught up. */
  firstSeen: Map<string, number | null>;
  /** Queued inputs seen on the previous call. */
  known: Set<string>;
  /** Last steering result, reused while it holds the same entries (keeps the timeline's pending list stable). */
  last: readonly SteeringInput[];
}

type Seen = SteerHandoffSeen;

export const NO_STEERING: readonly SteeringInput[] = [];
export const NO_QUEUED: readonly QueuedInput[] = [];

export const newSteerHandoffSeen = (): SteerHandoffSeen => ({ key: null, firstSeen: new Map(), known: new Set(), last: NO_STEERING });

/** Pure part of useSteerHandoff (exported for tests): updates seen and returns the split plus the next expiry. */
export function splitSteerHandoff(
  seen: Seen,
  key: string | null,
  queued: readonly QueuedInput[],
  steering: readonly SteeringInput[],
  caughtUp: boolean,
  now: number,
): SteerHandoff & { readonly nextExpiry: number | null } {
  // The first call for a thread sees what was there before the view opened: nothing in it is new.
  const opening = seen.key !== key;
  if (opening) {
    seen.key = key;
    seen.firstSeen = new Map();
    seen.known = new Set();
    seen.last = NO_STEERING;
  }
  const live = new Set<string>();
  const handedOff: SteeringInput[] = [];
  const held = new Set<string>();
  let nextExpiry: number | null = null;
  for (const s of steering) {
    if (s.phase === "sending") {
      handedOff.push(s);
      continue;
    }
    live.add(s.inputId);
    if (!seen.firstSeen.has(s.inputId)) seen.firstSeen.set(s.inputId, caughtUp && !opening && !seen.known.has(s.inputId) ? now : null);
    const first = seen.firstSeen.get(s.inputId) ?? null;
    if (first === null) continue;
    const expiry = first + STEER_HANDOFF_GRACE_MS;
    if (now >= expiry) continue;
    handedOff.push(s);
    held.add(s.inputId);
    if (nextExpiry === null || expiry < nextExpiry) nextExpiry = expiry;
  }
  for (const id of seen.firstSeen.keys()) if (!live.has(id)) seen.firstSeen.delete(id);
  seen.known = new Set(queued.map((q) => q.inputId));
  const same = handedOff.length === seen.last.length && handedOff.every((s, i) => s === seen.last[i]);
  if (!same) seen.last = handedOff.length === 0 ? NO_STEERING : handedOff;
  return {
    queued: held.size === 0 ? queued : queued.filter((q) => !held.has(q.inputId)),
    steering: seen.last,
    nextExpiry,
  };
}

/** Splits a thread's queue between the queue banner and steers still on their way into the running turn. */
export function useSteerHandoff(params: {
  /** The thread on screen; a new key forgets what was seen. */
  readonly threadKey: string | null;
  readonly queued: readonly QueuedInput[];
  readonly steering: readonly SteeringInput[];
  readonly caughtUp: boolean;
}): SteerHandoff {
  const seen = useRef<Seen>(newSteerHandoffSeen());
  // Kept render-time on purpose: a steer's first-seen time is the clock at the render that first draws it, so it can go
  // straight to the timeline. Recording it in an effect would draw it in the queue banner for one commit first, and a
  // bare Date.now() in the body would be cached by the compiler. The bookkeeping and the clock run on every render.
  const split = useRenderPhase(() => splitSteerHandoff(seen.current, params.threadKey, params.queued, params.steering, params.caughtUp, Date.now()));
  // Drawn again when the next steer's grace ends. useDeadlinePassed is not enough: the split then has no expiry left, so its
  // answer is false again in that same render, and React drops a render in which nothing changed.
  useNowAfter(split.nextExpiry);
  return split;
}

