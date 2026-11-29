import type { DirectRoute } from "./generated/DirectRoute.ts";

/** Narrow a forward-compatible route to the values understood by this build. */
export function isKnownDirectRoute(value: DirectRoute | null | undefined): value is "lan" | "tailscale" {
  return value === "lan" || value === "tailscale";
}
