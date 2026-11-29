// Which cursor report a surface keeps. Lifted from GOAT v1 @ 916b5ccc1b2:
// apps/desktop/src/preview/CursorStateOrdering.ts:16-61 (acceptsCursorState, acceptsPointerCursor,
// acceptsLegacyPointer) and apps/web/src/browser/agentCursorOwner.ts:13-30 (agentCursorAfterState).
// Same rules; typed on the GOAT 2 wire AgentCursorSnapshot.
import type { AgentCursorOwner, AgentCursorSnapshot } from "@goat2/contracts-rs";

const gone = (s: AgentCursorSnapshot): boolean => s.phase === "hidden" || s.phase === "yielded";

/** Same owner and generation: environment, run, turn and target all match. */
export const sameOwner = (a: AgentCursorOwner, b: AgentCursorOwner): boolean =>
  a.environmentId === b.environmentId &&
  a.runId === b.runId &&
  a.turnId === b.turnId &&
  a.targetId === b.targetId &&
  a.generation === b.generation;

/**
 * Whether a state report replaces the one a surface holds. Within one owner a report must be newer,
 * and a hidden or yielded cursor stays down until the next generation. Another owner takes over
 * only after the current one is down or with a higher generation.
 */
export function acceptsCursorState(
  previous: AgentCursorSnapshot | undefined,
  next: AgentCursorSnapshot,
): boolean {
  if (previous === undefined) return true;
  if (sameOwner(previous.identity, next.identity))
    return next.identity.sequence > previous.identity.sequence && (!gone(previous) || gone(next));
  return gone(previous) || next.identity.generation > previous.identity.generation;
}

/** A pointer that carries the state it was drawn under may also repeat that exact state. */
export function acceptsPointerCursor(
  previous: AgentCursorSnapshot | undefined,
  next: AgentCursorSnapshot,
): boolean {
  return (
    acceptsCursorState(previous, next) ||
    (previous !== undefined &&
      !gone(previous) &&
      previous.phase === next.phase &&
      sameOwner(previous.identity, next.identity) &&
      previous.identity.sequence === next.identity.sequence)
  );
}

/** A pointer without an owner draws only when no owner holds the target. */
export const acceptsLegacyPointer = (previous: AgentCursorSnapshot | undefined): boolean =>
  previous === undefined || gone(previous);

/**
 * The drawn cursor after an owner reports its phase: a hidden or yielded phase, or a report from
 * another owner, removes it; its own owner's report keeps the drawn cursor and takes the new state.
 */
export function agentCursorAfterState(
  current: AgentCursorSnapshot | null,
  state: AgentCursorSnapshot,
): AgentCursorSnapshot | null {
  if (gone(state)) return null;
  if (current === null || !sameOwner(current.identity, state.identity)) return null;
  const point = state.point ?? current.point;
  return { ...current, ...state, ...(point === undefined ? {} : { point }) };
}
