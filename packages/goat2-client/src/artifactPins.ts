// Parity-Pair: crates/goat2-client-core/src/domains/artifacts/projection.rs
// Retention pins on durable artifact versions: which pin control a version offers, on every surface that shows them
// (web ArtifactViewer, phone ArtifactsBrowser). The host keeps a pinned version through retention and refuses a pin
// past its cap (goat2-contracts artifact.rs ARTIFACT_MAX_PINNED_VERSIONS, error code pinned_version_limit_exceeded).

/** The host's cap on pinned versions per artifact (goat2-contracts ARTIFACT_MAX_PINNED_VERSIONS). */
export const ARTIFACT_MAX_PINNED_VERSIONS = 25;

export type ArtifactPinToggle =
  | { readonly action: "pin" | "unpin"; readonly disabled: false }
  | { readonly action: "pin"; readonly disabled: true; readonly reason: "limit" | "offline" }
  | { readonly action: "unpin"; readonly disabled: true; readonly reason: "offline" };

/** What the pin control of one version does: unpin a pinned one, pin another unless the cap is reached. */
export function artifactPinToggle(
  versions: ReadonlyArray<{ readonly version: number; readonly pinned: boolean }>,
  version: number,
  connected: boolean,
): ArtifactPinToggle {
  const pinned = versions.find((v) => v.version === version)?.pinned === true;
  if (!connected) {
    return pinned ? { action: "unpin", disabled: true, reason: "offline" } : { action: "pin", disabled: true, reason: "offline" };
  }
  if (pinned) return { action: "unpin", disabled: false };
  return versions.filter((v) => v.pinned).length >= ARTIFACT_MAX_PINNED_VERSIONS
    ? { action: "pin", disabled: true, reason: "limit" }
    : { action: "pin", disabled: false };
}

/** The host refused a pin because the artifact already holds the most pinned versions. */
export function isArtifactPinLimitReason(reason: string | null | undefined): boolean {
  return reason === "pinned_version_limit_exceeded";
}
