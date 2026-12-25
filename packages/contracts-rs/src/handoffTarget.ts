// Hand-written (not generated): narrowing for HandoffTarget (lane P3-V stage 0).
// The unknown branch's kind is branded so a malformed known target cannot pass as unknown; this
// guard is how consumers reach the known shapes.
import type { HandoffTarget, HandoffTargetKnown } from "./generated/index.ts";

const KNOWN_HANDOFF_TARGET_KINDS: ReadonlySet<string> = new Set(["browser", "desktop", "phone", "mcp_sign_in"]);

/** True for a target kind this build knows (browser, desktop, phone or mcp_sign_in); false for one from a newer build. */
export function isKnownHandoffTarget(target: HandoffTarget): target is HandoffTargetKnown {
  return KNOWN_HANDOFF_TARGET_KINDS.has(target.kind);
}
