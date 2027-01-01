import { retryOnLadder } from "../preview/automation/ActionabilityRetry.ts";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import type { ObservedElement } from "../preview/automation/Observation.ts";
import { clickTargetBlocked } from "./ScreenTabClickTarget.ts";
import { quadCenter } from "./ScreenTabInput.ts";
import { resolveSelector } from "./ScreenTabSelector.ts";
import {
  findElementForTarget,
  isRefusal,
  refused,
  resolveTargetNode,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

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

// A drag end that fits several elements is refused before the start is scrolled into view. The end itself is looked up after
// that, because the page may draw other things into its elements while it scrolls.
export async function refuseSeveral(port: AutomationPort, tabRef: AgentTabRef, target: ScreenTabTarget): Promise<ScreenTabOutcome | null> {
  const found = target.kind === "selector" ? await resolveTargetNode(port, tabRef, target) : null;
  return found && "kind" in found && found.kind === "refused" && found.reason === "target_ambiguous" ? found : null;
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
    const obs = await port.observe(tabRef, { internal: true });
    if (isRefusal(obs)) return refused(obs.reason);
    if (target.kind !== "selector") return { element: findElementForTarget(port, tabRef, obs, target, null) };
    const queried = await resolveSelector(port, tabRef, target.selector, obs);
    if (typeof queried === "string") return refused(queried);
    return { element: findElementForTarget(port, tabRef, obs, target, queried.backendNodeId) };
  };
  return retryOnLadder({ attempt, retry: (found) => !("kind" in found) && found.element === null, until, now });
}

// Reuse one lease because the page can detect focus emulation changes.
// Take the baseline snapshot after the layer disappears so its removal cannot count as a click effect.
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
  const lease = await port.cdp(tabRef);
  if (isRefusal(lease)) return refused(lease.reason);
  try {
    return await retryOnLadder<ScreenTabOutcome | null>({
      attempt: async () => {
        if (now() >= deadline) return refused("expired");
        // The target may move while the layer leaves: its center is read for every try. Without one (or without the
        // lease, once a person takes over) the click itself finds out why.
        const quads = await lease.send("DOM.getContentQuads", {
          backendNodeId: node.backendNodeId,
          ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
        });
        const list = isRefusal(quads) ? null : quads.result["quads"];
        const center = Array.isArray(list) && list.length > 0 ? quadCenter(list[0]) : null;
        if (!center) return null;
        return (await clickTargetBlocked(port, lease, tabRef, target, { ...center, ...node }, deadline, true, button)) === "occluded" ? covered : null;
      },
      retry: (stop) => stop === covered,
      until,
      now,
    });
  } finally {
    lease.end();
  }
}
