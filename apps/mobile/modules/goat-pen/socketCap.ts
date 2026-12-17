// The machine socket cap's state, kept out of index.ts so the Rust transport (penTransportBridge.ts) reads it without
// loading the Go-linked GoatPen module (requireNativeModule("GoatPen") runs when index.ts loads). index.ts re-exports
// these, so the Go and Rust transports share one switch.

/** At most this many open machine sockets per phone when the cap is enforced (a racer may take one more). */
export const MAX_ACTIVE_SOCKETS = 2;

let enforceMachineSocketCap = process.env.EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP === "1";

export function isMachineSocketCapEnforced(): boolean {
  return enforceMachineSocketCap;
}

export function setEnforceMachineSocketCap(enabled: boolean): void {
  enforceMachineSocketCap = enabled;
}
