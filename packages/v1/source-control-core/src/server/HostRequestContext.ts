import * as Context from "effect/Context";

// GOAT 2 module (no GOAT 1 file): the admitted request context the forge helper binds to every request fiber, moved
// byte-for-byte from apps/forge-helper/src/host/settings.ts:8-16,29-35 so the adapted source-control servers in
// packages/v1 (scripts/v1-lift.d/forge_helper.txt) reach it without importing the helper app.
// Adapted from v1 apps/server/src/sourceControl/sourceControlHostSecrets.ts:1-135 at 25cd07b7.
// Values come exclusively from the admitted snapshot, never from settings or the environment.
export interface RequestCredential {
  readonly provider: string;
  readonly origin: string;
  readonly value: string;
  /** Bitbucket has two scalar slots; omitted means accessToken. */
  readonly field?: "accessToken" | "apiToken";
}
export interface RequestContext { readonly credential?: RequestCredential; readonly noWriteReplay?: boolean }
export class HostRequestContext extends Context.Service<HostRequestContext, RequestContext>()("goat2/forge/HostRequestContext") {}

export function normalizeDestination(value: string): string | null {
  try {
    const url = new URL(value.includes("://") ? value : `https://${value}`);
    if ((url.protocol !== "http:" && url.protocol !== "https:") || url.username || url.password || url.pathname !== "/" || url.search || url.hash) return null;
    return url.host.toLowerCase();
  } catch { return null; }
}
