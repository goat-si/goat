/**
 * GOAT Connect will replace upstream's Connect stack (Clerk sign-in plus the hosted relay). Until it ships,
 * the server and every client keep that stack off, even in builds that still carry Clerk or
 * relay public configuration, so a fresh install makes no Clerk or relay requests.
 */
const GOAT_CONNECT_ENABLED: boolean = false;

/** Read through this instead of the constant so tests can turn the feature on with a module mock. */
export function isGoatConnectEnabled(): boolean {
  return GOAT_CONNECT_ENABLED;
}

// Release artifacts must not link into the GOAT source repository (D-10), so the guide is
// Tailscale's own. GOAT 2 reaches a machine over Tailscale through Pen's direct path and never
// uses Tailscale HTTPS, so the guide is installing Tailscale on both devices; the pairing QR
// carries the machine's Tailscale address (CONTRACT v1.7 "Pairing QR").
const GOAT_CONNECT_TAILSCALE_GUIDE_URL = "https://tailscale.com/kb/1017/install";

export const GOAT_CONNECT_COMING_SOON = {
  title: "GOAT Connect",
  status: "Unavailable",
  description: "Connect with Tailscale for now.",
  guideUrl: GOAT_CONNECT_TAILSCALE_GUIDE_URL,
} as const;

export const GOAT_CONNECT_CLI_COMING_SOON_MESSAGE =
  "GOAT Connect is unavailable in this build. Use `goat pair --tailscale` to connect a device over Tailscale.";

export function isGoatConnectPushEnabled(): boolean {
  return false;
}

export function isGoatConnectPushAvailable(): boolean {
  return isGoatConnectEnabled() && isGoatConnectPushEnabled();
}
