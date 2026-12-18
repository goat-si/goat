// The launch's direct-hint owner (#6227 L1-A): undefined until App evaluates (claimPenDirectHintOwner in
// penDirectAddrs.ts), then the claimed (or inherited) GoatPenRs store, or null when this JS runtime does not own the file
// (mobile Pen L3-A: Rust then keeps hints in memory and forgets discard the file). Kept on globalThis so the claim
// survives JS re-evaluation. A leaf module.

export interface PenDirectHintNative {
  claimDirectHints(): boolean;
  directHintsReady(timeoutMs: number): Promise<boolean>;
  directHintsForget(nodeIds: readonly string[]): Promise<void>;
  directHintsForgetStoredBefore(nodeIds: readonly string[], atMs: number): Promise<void>;
  directHintsClear(): Promise<void>;
  directHintsNetworkChanged(): Promise<void>;
  /** Whether this process already has the Rust provider (a JS reload inherits it); absent before L3-A. */
  directHintsClaimed?(): boolean;
  /** Deletes the unclaimed hint file without loading it; false once a provider owns it. Absent before L3-A. */
  discardDirectHints?(): Promise<boolean>;
}

export const penDirectHintSlot = globalThis as typeof globalThis & {
  __GOAT_PEN_DIRECT_HINT_OWNER__?: PenDirectHintNative | null;
  /** The GoatPenRs module of a runtime that does not own the file (it forgets by discarding the file). */
  __GOAT_PEN_DIRECT_HINT_UNOWNED__?: PenDirectHintNative | null;
};

export function rustPenDirectHints(): PenDirectHintNative | null {
  return penDirectHintSlot.__GOAT_PEN_DIRECT_HINT_OWNER__ ?? null;
}
