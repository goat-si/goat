// CAPTCHAs and bot challenges. Only a person answers one: an observation names it, and nothing that could act on the page is
// sent while it shows. The direct engine does the same in crates/goat2-host-screen/src/direct_cdp/challenge.rs.
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";

/** Ops that reach the page or change how it sees the browser. Reading, leaving it and the person's own input stay possible. A saved login or secret keeps its own checks. */
const COULD_ACT: ReadonlySet<string> = new Set([
  "click", "hover", "scroll", "select_text", "emulate", "type_text", "paste", "press_key", "set_value", "select", "drag", "upload", "evaluate", "wait_for_function", "route", "clear_storage",
]);

type Port = Pick<AutomationPort, "visibleChallenge" | "wakeAgentTab">;

/** Gets the tab ready for a step. Answers why nothing may be sent to it now, or null. */
export async function heldBack(port: Port, request: Record<string, unknown>, ref: AgentTabRef, deadline: number, now: () => number): Promise<string | null> {
  const op = String(request["op"]);
  // A tab that hibernated for idleness wakes before any step but close (AutomationAgentTabSleep.ts).
  if (op !== "close" && port.wakeAgentTab) {
    await port.wakeAgentTab(ref, deadline);
    if (now() >= deadline) return "expired";
  }
  // A reset only takes back what the agent changed. The host sends one after every cell that emulated.
  const emulation = request["emulation"] as { readonly reset?: unknown } | undefined;
  if (!COULD_ACT.has(op) || (op === "emulate" && emulation?.reset === true)) return null;
  const shown = await port.visibleChallenge?.(ref);
  if (shown === undefined || shown === false) return null;
  return typeof shown === "string" ? shown : "bot_challenge";
}

/** The observation, with the challenge the page shows. */
export async function withChallenge(port: Port, ref: AgentTabRef, value: Record<string, unknown>): Promise<Record<string, unknown>> {
  const challenge = await port.visibleChallenge?.(ref);
  return challenge === false || (typeof challenge === "object" && challenge !== null)
    ? { ...value, challenge }
    : value;
}
