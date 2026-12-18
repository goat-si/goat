// The machine socket cap's state for the Rust transport (penTransportBridge.ts). Mobile Pen L3-A moved it here from the
// Go package (modules/goat-pen/socketCap.ts, deleted with that package in L3-B), so no production module imports the Go
// package at runtime.

/** At most this many open machine sockets per phone when the cap is enforced (a racer may take one more). */
export const MAX_ACTIVE_SOCKETS = 2;

let enforceMachineSocketCap = process.env.EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP === "1";

export function isMachineSocketCapEnforced(): boolean {
  return enforceMachineSocketCap;
}

export function setEnforceMachineSocketCap(enabled: boolean): void {
  enforceMachineSocketCap = enabled;
}
