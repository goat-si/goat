// A session's state for a person, and the steps that fit it. Only a step a person presses can start a machine: reads never do.
import type { CloudAgentCapabilities, CloudAgentSessionState } from "@goat2/contracts-rs";
import type { WebTranslationKey } from "../i18n/index.ts";

export type CloudTone = "needs" | "working" | "failed" | "quiet";

const STATES: Readonly<Record<string, { readonly label: WebTranslationKey; readonly tone: CloudTone }>> = {
  submitting: { label: "cloudAgents.state.submitting", tone: "working" },
  booting: { label: "cloudAgents.state.booting", tone: "working" },
  running: { label: "cloudAgents.state.running", tone: "working" },
  waiting_input: { label: "cloudAgents.state.waitingInput", tone: "needs" },
  budget_paused: { label: "cloudAgents.state.budgetPaused", tone: "needs" },
  pr_ready: { label: "cloudAgents.state.prReady", tone: "quiet" },
  sleeping: { label: "cloudAgents.state.sleeping", tone: "quiet" },
  expired: { label: "cloudAgents.state.expired", tone: "quiet" },
  failed: { label: "cloudAgents.state.failed", tone: "failed" },
  unknown: { label: "cloudAgents.state.unknown", tone: "needs" },
  // The provider takes the work and does not tell where it is.
  not_reported: { label: "cloudAgents.state.notReported", tone: "quiet" },
};

/** A state from a newer host reads as unknown, without asking a person for anything. */
export const cloudState = (lifecycle: string) =>
  (Object.hasOwn(STATES, lifecycle) ? STATES[lifecycle] : undefined) ?? { label: "cloudAgents.state.other" as const, tone: "quiet" as const };

/** Asking the provider makes sense only while something moves there. Every other session shows what the host knows. */
export const asksProvider = (lifecycle: string): boolean => cloudState(lifecycle).tone === "working";

/** Whether a person's "Check now" can learn anything: the provider confirmed the session and tells about it. After a lost message, one without
 *  a page (Antigravity) only repeats that nothing is known. */
export const canCheck = (session: Pick<CloudAgentSessionState, "lifecycle" | "sessionId" | "url">, can: CloudAgentCapabilities | null): boolean =>
  session.sessionId !== undefined && can?.readStatus !== false && !(session.lifecycle === "unknown" && session.url === undefined);

export type CloudStep = "sleep" | "wake" | "keepAwake" | "cancelKeepAwake" | "raiseBudgetAndResume" | "stop";
/** message: goes to a machine that is on. wake: the message starts the machine, so its button says so. */
export type CloudMessageMode = "message" | "wake" | null;

export interface CloudSteps { readonly steps: ReadonlyArray<CloudStep>; readonly message: CloudMessageMode }
const NONE: CloudSteps = { steps: [], message: null };

export function cloudSteps(session: Pick<CloudAgentSessionState, "lifecycle" | "sessionId" | "keepAwake">, can: CloudAgentCapabilities | null): CloudSteps {
  // The host refuses every step on a session the provider has not confirmed.
  if (!can || session.sessionId === undefined) return NONE;
  // Absent means yes: hosts before the two fields took messages and stops everywhere.
  const stop: ReadonlyArray<CloudStep> = can.stop === false ? [] : ["stop"];
  const message = (mode: CloudMessageMode): CloudMessageMode => (can.send === false ? null : mode);
  const steps: CloudStep[] = [];
  const awake = () => {
    if (can.keepAwake) steps.push(session.keepAwake === true ? "cancelKeepAwake" : "keepAwake");
    if (can.sleep) steps.push("sleep");
    steps.push(...stop);
  };
  switch (session.lifecycle) {
    case "booting":
      return { steps: stop, message: null };
    case "running":
      awake();
      return { steps, message: can.steer ? message("message") : null };
    case "waiting_input":
    case "pr_ready":
      awake();
      return { steps, message: message("message") };
    case "budget_paused":
      return { steps: can.spendingLimit ? ["raiseBudgetAndResume", ...stop] : stop, message: null };
    case "sleeping":
      // Some providers wake a machine only through a message.
      return { steps: can.sleep ? ["wake", ...stop] : stop, message: message("wake") };
    case "not_reported":
      // The provider takes messages and says nothing about the machine: a message may start it, and there is no known work to stop.
      return { steps: [], message: message("wake") };
    default:
      return NONE;
  }
}
