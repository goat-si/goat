import { CENTER_SCRIPT, isolatedWorld, readFrameTree, readTopFrameId, resolveInWorld, type FrameTree, type Send } from "./AutomationPortShared.ts";

/**
 * Where a click aimed at an element would land: on it, outside the visible area, or on something covering it. via_label:
 * on the label of the field it aims at, or on the code editor whose input catcher it aims at: only a left click passes on
 * to the target. occluded_by_sticky: on a fixed or sticky bar at an edge of the page or of a scroll container, which
 * scrolling the target away from that edge clears.
 */
export type ClickTargetState = "visible" | "via_label" | "not_in_viewport" | "occluded" | "occluded_by_sticky" | "unknown";

type Point = { readonly x: number; readonly y: number };
type Target = { readonly backendNodeId: number; readonly frameId?: string };

/** The CDP sender of a frame's own target (undefined: the top document); null when the frame cannot be reached. */
export type FrameSendLookup = (frameId: string | undefined) => Promise<Send | null>;

const MAX_FRAME_DEPTH = 8;
const CLICK_TARGET_WORLD_NAME = "goat2-click-target-probe";

/** Calls center_by_id.js on the node in an isolated world of its frame. */
async function askCenter(send: Send, target: Target, options: Record<string, unknown>): Promise<unknown> {
  const frameId = target.frameId ?? (await readTopFrameId(send));
  const executionContextId = frameId === null ? null : await isolatedWorld(send, frameId, CLICK_TARGET_WORLD_NAME);
  const objectId = executionContextId === null ? null : await resolveInWorld(send, target.backendNodeId, executionContextId);
  if (objectId === null) return "unavailable";
  try {
    const reply = (await send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: CENTER_SCRIPT,
      arguments: [{ objectId }, { value: { dialogs: true, ...options } }],
      returnByValue: true,
      silent: true,
    })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } } | null;
    return reply?.exceptionDetails === undefined ? reply?.result?.value : undefined;
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

/** The state a hit test answered, and the point it tested in the viewport of that session's document. */
function readLanding(answer: unknown): { readonly state: ClickTargetState; readonly at: Point | null } {
  const { state, pinned, x, y } = (answer ?? {}) as { readonly state?: unknown; readonly pinned?: unknown; readonly x?: unknown; readonly y?: unknown };
  const known = state === "visible" || state === "via_label" || state === "not_in_viewport" || state === "occluded" ? state : "unknown";
  return { state: known === "occluded" && pinned === true ? "occluded_by_sticky" : known, at: typeof x === "number" && typeof y === "number" ? { x, y } : null };
}

function parentIdOf(tree: FrameTree | undefined, frameId: string): string | null {
  const pending = tree ? [tree] : [];
  for (let node = pending.pop(); node !== undefined; node = pending.pop()) {
    if (node.frame?.id === frameId) return typeof node.frame.parentId === "string" ? node.frame.parentId : null;
    pending.push(...(node.childFrames ?? []));
  }
  return null;
}

/** Center of the node's box in the top-level viewport (child-frame senders translate quads there, OopifRouting.ts). */
async function topViewportCenter(send: Send, backendNodeId: number): Promise<Point | null> {
  const reply = (await send("DOM.getContentQuads", { backendNodeId })) as { readonly quads?: ReadonlyArray<ReadonlyArray<unknown>> } | null;
  const quad = reply?.quads?.[0];
  if (!quad || quad.length < 8 || !quad.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const [x1 = 0, y1 = 0, x2 = 0, y2 = 0, x3 = 0, y3 = 0, x4 = 0, y4 = 0] = quad;
  return { x: (x1 + x2 + x3 + x4) / 4, y: (y1 + y2 + y3 + y4) / 4 };
}

// An overlay in any parent document can cover the iframe even if the target passes its own hit test. Answers the point in
// the frame's own viewport when every document around it shows the frame there.
async function throughParents(sendFor: FrameSendLookup, topFrameId: string, frameId: string, point: Point): Promise<Point | "occluded" | "not_in_viewport" | null> {
  const hops: Array<{ readonly send: Send; readonly owner: Target }> = [];
  for (let current = frameId; current !== topFrameId; ) {
    const own = hops.length < MAX_FRAME_DEPTH ? await sendFor(current) : null;
    const parentFrameId = own ? parentIdOf(await readFrameTree(own), current) : null;
    const send = parentFrameId === null ? null : await sendFor(parentFrameId === topFrameId ? undefined : parentFrameId);
    if (parentFrameId === null || !send) return null;
    const owner = (await send("DOM.getFrameOwner", { frameId: current })) as { readonly backendNodeId?: unknown } | null;
    if (typeof owner?.backendNodeId !== "number") return null;
    hops.unshift({ send, owner: { backendNodeId: owner.backendNodeId, frameId: parentFrameId } });
    current = parentFrameId;
  }
  let at = point;
  for (const { send, owner } of hops) {
    const shown = readLanding(await askCenter(send, owner, { into: at }));
    // Scrolling the target clears a bar of its own document only: one of a parent document covers it like any layer.
    if (shown.state === "occluded_by_sticky") return "occluded";
    if (shown.state === "occluded" || shown.state === "not_in_viewport") return shown.state;
    if (shown.state !== "visible" || !shown.at) return null;
    at = shown.at;
  }
  return at;
}

/**
 * Hit-tests the click point (in the top-level viewport) or the target's center. fileInput: the target's own file input
 * may lie over it. A parent document that cannot be read leaves the answer to the hit test inside the frame.
 */
export async function probeClickTargetAcrossFrames(
  sendFor: FrameSendLookup,
  target: Target,
  point: Point | null,
  options: { readonly fileInput?: boolean } = {},
): Promise<ClickTargetState | "unavailable"> {
  const top = await sendFor(undefined);
  const topFrameId = top ? await readTopFrameId(top) : null;
  if (!top || topFrameId === null) return "unavailable";
  const { backendNodeId, frameId = topFrameId } = target;
  const own = frameId === topFrameId ? top : await sendFor(frameId);
  if (!own) return "unavailable";
  let at = point;
  if (frameId !== topFrameId) {
    const aimed = point ?? (await topViewportCenter(own, backendNodeId).catch(() => null));
    const within = aimed ? await throughParents(sendFor, topFrameId, frameId, aimed).catch(() => null) : null;
    if (typeof within === "string") return within;
    at = within;
  }
  const answer = await askCenter(own, { backendNodeId, frameId }, { button: "any", stay: true, ...(at ? { at } : {}), ...options });
  return answer === "unavailable" ? answer : readLanding(answer).state;
}

/** Scrolls a target out from under the bar that covers its center. False when none does: nothing is scrolled then. */
export async function scrollClearOfStickyInIsolatedWorld(send: Send, target: Target): Promise<boolean | "unavailable"> {
  const before = await askCenter(send, target, { button: "any", stay: true });
  if (before === "unavailable") return before;
  if (readLanding(before).state !== "occluded_by_sticky") return false;
  await askCenter(send, target, { button: "any" });
  return true;
}
