// The host-wide computer use emergency stop (computer_use_state frames), folded into the client's snapshot.
// Used by Web (apps/web/src/host/client/frames.ts).

export interface ComputerUseStateSnapshot {
  readonly emergencyStopped: boolean;
  readonly reason: string | null;
  readonly stoppedAt: number | null;
}

export const INITIAL_COMPUTER_USE_STATE: ComputerUseStateSnapshot = {
  emergencyStopped: false,
  reason: null,
  stoppedAt: null,
};

/** The fields a computer_use_state frame carries, read defensively. */
export interface ComputerUseStateFrame {
  readonly emergencyStopped?: unknown;
  readonly reason?: unknown;
  readonly stoppedAt?: unknown;
}

/** The next state (`prev` itself when nothing changed) and whether an emergency stop started with this frame. A blank
 * reason, a non-finite time or a flag other than true read as absent. */
export function foldComputerUseState(
  prev: ComputerUseStateSnapshot,
  frame: ComputerUseStateFrame,
): { readonly state: ComputerUseStateSnapshot; readonly stoppedNow: boolean } {
  const next: ComputerUseStateSnapshot = {
    emergencyStopped: frame.emergencyStopped === true,
    reason: typeof frame.reason === "string" && frame.reason.trim().length > 0 ? frame.reason : null,
    stoppedAt: typeof frame.stoppedAt === "number" && Number.isFinite(frame.stoppedAt) ? frame.stoppedAt : null,
  };
  const changed = prev.emergencyStopped !== next.emergencyStopped || prev.reason !== next.reason || prev.stoppedAt !== next.stoppedAt;
  return { state: changed ? next : prev, stoppedNow: !prev.emergencyStopped && next.emergencyStopped };
}
