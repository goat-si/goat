import type { RuntimeMode } from "@goat2/contracts-rs";

const KNOWN: ReadonlyArray<string> = ["approval-required", "auto-accept-edits", "auto", "full-access"];

/**
 * A runtime mode this helper knows, or the most restrictive one: a mode from a newer GOAT
 * (contracts RuntimeMode::Unknown) never maps to anything wider than approval-required.
 */
export function knownRuntimeMode(mode: unknown): RuntimeMode {
  return typeof mode === "string" && KNOWN.includes(mode) ? (mode as RuntimeMode) : "approval-required";
}
