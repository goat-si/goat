// Compare-and-write for field writes (type_text, set_value, select): a person's edit made while
// the agent yielded is never overwritten blindly (AutomationCollabGuards).
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { refused, type ScreenTabOutcome } from "./ScreenTabVerify.ts";

export interface FieldNode {
  readonly backendNodeId: number;
  readonly frameId?: string;
}

/** A refusal (nothing sent) when a person changed `node` since the agent last knew its value. */
export async function refuseIfHumanEdited(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined): Promise<ScreenTabOutcome | null> {
  if (!node || typeof port.verifyHumanEdits !== "function") return null;
  const blocked = await port.verifyHumanEdits(tabRef, node.backendNodeId, node.frameId);
  return blocked ? refused(blocked.reason) : null;
}

/** Records what `node` holds after the agent's write landed (`null` when the result is not known exactly). */
export function noteFieldWrite(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined, value: string | null, outcome: ScreenTabOutcome): ScreenTabOutcome {
  if (node && outcome.kind === "ok") port.noteAgentFieldWrite?.(tabRef, node.backendNodeId, value);
  return outcome;
}
