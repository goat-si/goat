// Seam (lane P3-F): replaces v1 packages/client-runtime/src/state/assets.ts @916b5cc for the media actions'
// `resolveAssetUrl` (v1 :63-74). GOAT 2's host serves minted asset URLs at its own origin (P3-R asset route), with no
// environment route prefix, so a relative URL resolves against the host's HTTP base.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function resolveAssetUrl(httpBaseUrl: string, relativeUrl: string): string | null {
  try {
    return new URL(relativeUrl, httpBaseUrl).toString();
  } catch {
    return null;
  }
}
