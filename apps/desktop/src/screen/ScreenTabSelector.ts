import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import type { Observation } from "../preview/automation/Observation.ts";
import { findByRoleSelector, parseRoleSelector } from "./ScreenTabRoleMatch.ts";

/**
 * The one element a selector names for an action, or the reason of a refusal. One that fits several elements is refused,
 * unless ">> nth=N" names one of them.
 */
export async function resolveSelector(
  port: AutomationPort,
  tabRef: AgentTabRef,
  selector: string,
  observed?: Observation,
): Promise<{ readonly backendNodeId: number | null; readonly frameId?: string } | string> {
  const named = />>\s*nth=-?\d{1,6}\s*$/.test(selector);
  const roleQuery = parseRoleSelector(selector.replace(/\s*>>\s*nth=0\s*$/, ""));
  if (roleQuery) {
    const obs = observed ?? (await port.observe(tabRef, { internal: true }));
    if ("kind" in obs) return obs.reason;
    const match = findByRoleSelector(obs, roleQuery);
    if (!match) return { backendNodeId: null };
    const others = { ...obs, elements: obs.elements.filter((el) => el !== match) };
    if (!named && findByRoleSelector(others, roleQuery)) return "target_ambiguous";
    return { backendNodeId: match.backendNodeId, frameId: match.frameId };
  }
  const found = await port.querySelector(tabRef, selector);
  if ("kind" in found) return found.reason;
  if (found.backendNodeId === null || named) return found;
  const second = await port.querySelector(tabRef, `${selector} >> nth=1`);
  // A failed look for a second match is no answer. A wait may go on, as while the document changes.
  if ("kind" in second) return second.reason === "unavailable" ? "field_mismatch" : second.reason;
  return second.backendNodeId === null ? found : "target_ambiguous";
}
