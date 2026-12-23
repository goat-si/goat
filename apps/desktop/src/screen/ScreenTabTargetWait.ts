// How click and hover wait for their target with timeoutMs: until it is there, and for a click until nothing covers it.
// Every wait of one request ends at the same time, on the shared retry ladder, and sends nothing to the page.
import { retryOnLadder } from "../preview/automation/ActionabilityRetry.ts";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import type { ObservedElement } from "../preview/automation/Observation.ts";
import { clickTargetBlocked } from "./ScreenTabClickTarget.ts";
import { quadCenter } from "./ScreenTabInput.ts";
import {
  findByRoleSelector,
  findElementForTarget,
  isRefusal,
  parseRoleSelector,
  refused,
  resolveTargetNode,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

/** When a request's waits for its target end (one end for all of them), or undefined without a timeoutMs. */
export const targetWaitEnd = (timeoutMs: unknown, deadline: number, now: () => number): number | undefined =>
  typeof timeoutMs === "number" && timeoutMs > 0 ? Math.min(now() + timeoutMs, deadline) : undefined;

export async function resolveTargetNodeUntil(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  until: number | undefined,
  deadline: number,
  now: () => number,
): Promise<{ readonly backendNodeId: number; readonly frameId?: string } | ScreenTabOutcome> {
  return retryOnLadder({
    attempt: async () => (now() >= deadline ? refused("expired") : resolveTargetNode(port, tabRef, target)),
    retry: (found) => "kind" in found && found.kind === "refused" && found.reason === "field_mismatch",
    until,
    now,
  });
}

export async function resolveObservedElementForChecked(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  until: number | undefined,
  deadline: number,
  now: () => number,
): Promise<{ readonly element: ObservedElement | null } | ScreenTabOutcome> {
  const attempt = async (): Promise<{ readonly element: ObservedElement | null } | ScreenTabOutcome> => {
    if (now() >= deadline) return refused("expired");
    const obs = await port.observe(tabRef);
    if (isRefusal(obs)) return refused(obs.reason);
    if (target.kind !== "selector") return { element: findElementForTarget(port, tabRef, obs, target, null) };
    const roleQuery = parseRoleSelector(target.selector);
    if (roleQuery) return { element: findByRoleSelector(obs, roleQuery) };
    const queried = await port.querySelector(tabRef, target.selector);
    if (isRefusal(queried)) return refused(queried.reason);
    return { element: findElementForTarget(port, tabRef, obs, target, queried.backendNodeId) };
  };
  return retryOnLadder({ attempt, retry: (found) => !("kind" in found) && found.element === null, until, now });
}

/**
 * Waits for a layer over the target to go away, sending nothing. It ends before the click reads the page state its
 * result is compared with, so the layer leaving never counts as the click's effect.
 */
export async function refuseWhileCovered(
  port: AutomationPort,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  node: { readonly backendNodeId: number; readonly frameId?: string },
  button: "left" | "right",
  until: number,
  deadline: number,
  now: () => number,
): Promise<ScreenTabOutcome | null> {
  if (typeof port.probeClickTarget !== "function") return null;
  const covered = refused("occluded");
  return retryOnLadder<ScreenTabOutcome | null>({
    attempt: async () => {
      if (now() >= deadline) return refused("expired");
      const lease = await port.cdp(tabRef);
      if (isRefusal(lease)) return refused(lease.reason);
      try {
        // The target may move while the layer leaves: its center is read for every try.
        const quads = await lease.send("DOM.getContentQuads", {
          backendNodeId: node.backendNodeId,
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
        });
        const list = isRefusal(quads) ? null : quads.result["quads"];
        const center = Array.isArray(list) && list.length > 0 ? quadCenter(list[0]) : null;
        if (!center) return null;
        return (await clickTargetBlocked(port, lease, tabRef, target, { ...center, ...node }, deadline, true, button)) === "occluded" ? covered : null;
      } finally {
        lease.end();
      }
    },
    retry: (stop) => stop === covered,
    until,
    now,
  });
}
