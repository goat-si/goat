// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browser/openEnvironmentUrl.ts @916b5cc. GOAT 2 runs on this machine with no environment media routes: media URLs open as they are (v1's no-environment branch), and links open in the system browser through window.open, which the Dev app hands to the OS.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentLoopbackUrl } from "../../../../../../packages/v1/client-runtime/src/connection/environmentLoopbackUrl.ts";
import type { EnvironmentId } from "@goat/contracts";
import { resolveProtocolRelativeMediaUrl } from "../../components/media/mediaContent.ts";
import { isElectronRenderer } from "../../env.ts";

export function readEnvironmentMediaConnection(_environmentId: EnvironmentId) {
  return {
    connection: null,
    isDesktopRenderer: isElectronRenderer(),
    normalizeUri: resolveProtocolRelativeMediaUrl,
  };
}

export function readEnvironmentMediaRoute(_environmentId: EnvironmentId | null, url: string): EnvironmentLoopbackUrl {
  return { _tag: "Open", url: resolveProtocolRelativeMediaUrl(url) };
}

export function isEnvironmentUrlUnreachableError(_error: unknown): _error is { readonly message: string } {
  return false;
}

export async function openEnvironmentUrlExternally(_environmentId: EnvironmentId, url: string): Promise<void> {
  if (typeof window === "undefined") return;
  window.open(url, "_blank", "noopener,noreferrer");
}

export function urlNeedsEnvironmentRoute(_environmentId: EnvironmentId | null, _url: string): boolean {
  return false;
}
