// Moved to @goat2/client (Cut 2C): apps/mobile imports it from there; v1 callers keep this path.
export * from "@goat2/client/goat-connect";

// No production caller outside v1 uses this, so it stays with v1 instead of shipping in @goat2/client without a caller.
export const GOAT_CONNECT_CLI_COMING_SOON_MESSAGE =
  "GOAT Connect is unavailable in this build. Use `goat pair --tailscale` to connect a device over Tailscale.";
