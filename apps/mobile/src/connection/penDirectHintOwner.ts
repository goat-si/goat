// The launch's direct-hint owner (#6227 L1-A): undefined until App evaluates (claimPenDirectHintOwner in
// penDirectAddrs.ts), then the claimed GoatPenRs store for a Rust launch or null for Go. Kept on globalThis so the claim
// survives JS re-evaluation. A leaf module: penRelays.ts reads the same per-launch provider choice without importing the
// socket layer.

export interface PenDirectHintNative {
  claimDirectHints(): boolean;
  directHintsReady(timeoutMs: number): Promise<boolean>;
  directHintsForget(nodeIds: readonly string[]): Promise<void>;
  directHintsForgetStoredBefore(nodeIds: readonly string[], atMs: number): Promise<void>;
  directHintsClear(): Promise<void>;
  directHintsNetworkChanged(): Promise<void>;
}

export const penDirectHintSlot = globalThis as typeof globalThis & {
  __GOAT_PEN_DIRECT_HINT_OWNER__?: PenDirectHintNative | null;
};

export function rustPenDirectHints(): PenDirectHintNative | null {
  return penDirectHintSlot.__GOAT_PEN_DIRECT_HINT_OWNER__ ?? null;
}
