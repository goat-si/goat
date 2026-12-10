import { describe, expect, it } from "vitest";
import { ARTIFACT_MAX_PINNED_VERSIONS, artifactPinToggle, isArtifactPinLimitReason } from "./artifactPins.ts";

const versions = (pinned: number, total = pinned + 1) =>
  Array.from({ length: total }, (_, i) => ({ version: i + 1, pinned: i < pinned }));

describe("artifactPinToggle", () => {
  it("unpins a pinned version and pins another while under the host's cap", () => {
    expect(artifactPinToggle(versions(1, 3), 1, true)).toEqual({ action: "unpin", disabled: false });
    expect(artifactPinToggle(versions(1, 3), 2, true)).toEqual({ action: "pin", disabled: false });
  });

  it("refuses a pin past the host's cap of pinned versions, never an unpin", () => {
    const full = versions(ARTIFACT_MAX_PINNED_VERSIONS);
    expect(artifactPinToggle(full, ARTIFACT_MAX_PINNED_VERSIONS + 1, true)).toEqual({ action: "pin", disabled: true, reason: "limit" });
    expect(artifactPinToggle(full, 1, true)).toEqual({ action: "unpin", disabled: false });
  });

  it("disables both while the owning machine is out of reach", () => {
    expect(artifactPinToggle(versions(1, 2), 1, false)).toEqual({ action: "unpin", disabled: true, reason: "offline" });
    expect(artifactPinToggle(versions(1, 2), 2, false)).toEqual({ action: "pin", disabled: true, reason: "offline" });
  });

  it("matches the host's cap and refusal code (goat2-contracts artifact.rs)", () => {
    expect(ARTIFACT_MAX_PINNED_VERSIONS).toBe(25);
    expect(isArtifactPinLimitReason("pinned_version_limit_exceeded")).toBe(true);
    expect(isArtifactPinLimitReason("version_conflict")).toBe(false);
    expect(isArtifactPinLimitReason(null)).toBe(false);
  });
});
