// Seam for v1 apps/web/src/connection/desktopLocal.ts (goat 916b5ccc1b2): GOAT 2's one environment is its own local
// host, never a v1 desktop-local backend or WSL distro.
import type { ConnectionTarget } from "../runtime-overrides/client-runtime/connection/index.ts";

export function isDesktopLocalConnectionTarget(_target: ConnectionTarget): boolean {
  return false;
}

export function isWslConnectionTarget(_target: ConnectionTarget): boolean {
  return false;
}

export function desktopLocalBackendId(_target: ConnectionTarget): string | null {
  return null;
}

export function readDesktopPrimaryBootstrap(): { readonly runningDistro?: string | null } | null {
  return null;
}
