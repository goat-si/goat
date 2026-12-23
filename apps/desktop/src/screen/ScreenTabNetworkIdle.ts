// The networkIdle part of a tab condition. A loaded page is not an idle one: only the tab's network record
// (AutomationNetworkIdle.ts) says so, and without that record the condition is refused.
import type { AgentTabRef, AutomationPort, AutomationRefusal } from "../preview/automation/AutomationPort.ts";

/** How long a wait goes on for a page whose earlier requests nobody saw, in case a new document is on its way. */
export const INCOMPLETE_RECORD_GRACE_MS = 2_000;
export const NETWORK_RECORD_INCOMPLETE = "network_record_incomplete";

export type NetworkIdleAnswer = "quiet" | "busy" | "incomplete";

/** "quiet" for a condition that does not ask about the network. */
export async function networkIdleOf(
  port: AutomationPort,
  tabRef: AgentTabRef,
  loadState: string | undefined,
): Promise<NetworkIdleAnswer | AutomationRefusal> {
  if (loadState !== "networkIdle") return "quiet";
  if (typeof port.networkIdleState !== "function") {
    return { kind: "refused", reason: "unavailable", nothingSent: true, message: "This desktop build keeps no network record for the tab." };
  }
  const read = await port.networkIdleState(tabRef);
  return "kind" in read ? read : read.state;
}
