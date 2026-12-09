import { MOBILE_HYBRID_SOCKET_CAP_ENABLED, mobileSocketGovernor } from "./governor-instance";
import type { MobileSocketGovernor } from "./mobile-socket-governor";

/** The governor machine sockets run under (platform.ts resolvePenSocketGovernor), without loading the platform layer. */
export function resolvePenSocketGovernor(): MobileSocketGovernor | undefined {
  return MOBILE_HYBRID_SOCKET_CAP_ENABLED ? mobileSocketGovernor : undefined;
}
