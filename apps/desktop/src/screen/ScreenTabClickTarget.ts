// Pre-click hit test (live retro 2026-12-11): a click whose target is clipped by its scroll container, outside the
// viewport or covered by another element is refused before any mouse event goes out, so the agent can scroll or
// close the layer and click again instead of getting an unknown outcome.
import type { AgentTabRef, AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { isRefusal, type ScreenTabTarget } from "./ScreenTabVerify.ts";

/** Why the click must not go out, or null to click. The probe failing open keeps today's click. */
export async function clickTargetBlocked(
  port: AutomationPort,
  lease: CdpLease,
  tabRef: AgentTabRef,
  target: ScreenTabTarget,
  point: { readonly x: number; readonly y: number; readonly backendNodeId?: number; readonly frameId?: string },
  deadline: number,
  /** Before the scroll only "occluded" matters, which the viewport fallback can never answer: skip that read. */
  probeOnly = false,
  /** A label passes on only a left click, so any other button counts it as covering its control. */
  button: "left" | "right" = "left",
): Promise<"not_in_viewport" | "occluded" | "occluded_by_sticky" | null> {
  if (target.kind === "point" || point.backendNodeId === undefined) return null;
  // The click point is in the top-level viewport (frame quads are translated there, OopifRouting.ts). The probe tells
  // a main-frame target (whose ref may name the top frame) from a child-frame one, which it tests inside its frame.
  if (typeof port.probeClickTarget === "function") {
    const probed = await port.probeClickTarget(
      tabRef,
      { backendNodeId: point.backendNodeId, ...(point.frameId !== undefined ? { frameId: point.frameId } : {}) },
      { point: { x: point.x, y: point.y }, deadlineAt: deadline },
    );
    if (!isRefusal(probed)) {
      if (probed.state === "not_in_viewport" || probed.state === "occluded" || probed.state === "occluded_by_sticky") return probed.state;
      if (probed.state === "via_label") return button === "left" ? null : "occluded";
      if (probed.state === "visible") return null;
    }
  }
  if (probeOnly) return null;
  const metrics = await lease.send("Page.getLayoutMetrics", {});
  if (isRefusal(metrics)) return null;
  const viewport = (metrics.result["cssLayoutViewport"] ?? metrics.result["layoutViewport"]) as
    | { readonly clientWidth?: unknown; readonly clientHeight?: unknown }
    | undefined;
  const width = viewport?.clientWidth;
  const height = viewport?.clientHeight;
  if (typeof width !== "number" || typeof height !== "number" || width <= 0 || height <= 0) return null;
  return point.x < 0 || point.y < 0 || point.x >= width || point.y >= height ? "not_in_viewport" : null;
}

interface StickyScrollPort {
  scrollClearOfSticky?(
    ref: AgentTabRef,
    target: { readonly backendNodeId: number; readonly frameId?: string },
  ): Promise<{ readonly scrolled: boolean } | { readonly kind: "refused"; readonly reason: string }>;
}

/** Scrolls a resolved target out from under the sticky bar that covers it. True once the page was scrolled. */
export async function scrollClearOfSticky(
  port: AutomationPort & StickyScrollPort,
  tabRef: AgentTabRef,
  target: { readonly backendNodeId?: number; readonly frameId?: string },
): Promise<boolean> {
  if (target.backendNodeId === undefined || typeof port.scrollClearOfSticky !== "function") return false;
  const answer = await port.scrollClearOfSticky(tabRef, { backendNodeId: target.backendNodeId, ...(target.frameId !== undefined ? { frameId: target.frameId } : {}) });
  return !("kind" in answer) && answer.scrolled;
}

