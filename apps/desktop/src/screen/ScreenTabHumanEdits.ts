import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { refused, type ScreenTabOutcome } from "./ScreenTabVerify.ts";

export interface FieldNode {
  readonly backendNodeId: number;
  readonly frameId?: string;
}

// Without a node to compare, refuse the first write after human input.
export async function refuseIfHumanEdited(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined, requestId: string): Promise<ScreenTabOutcome | null> {
  if (typeof port.verifyHumanEdits !== "function") return null;
  const blocked = await port.verifyHumanEdits(tabRef, node?.backendNodeId ?? null, node?.frameId, requestId);
  return blocked ? refused(blocked.reason) : null;
}

/** Records what `node` holds after the agent's write landed (`null` when the result is not known exactly). */
export function noteFieldWrite(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined, value: string | null, outcome: ScreenTabOutcome): ScreenTabOutcome {
  if (node && outcome.kind === "ok") port.noteAgentFieldWrite?.(tabRef, node.backendNodeId, value);
  return outcome;
}
