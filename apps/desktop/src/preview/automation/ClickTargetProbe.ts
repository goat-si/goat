export * from "@goat2/browser-core/shared/clickTargetProbe";
import { probeClickTargetInIsolatedWorld, type ClickTargetState } from "@goat2/browser-core/shared/clickTargetProbe";

type Send = (method: string, params: Record<string, unknown>) => Promise<unknown>;
type Point = { readonly x: number; readonly y: number };

/** The CDP sender of a frame's own target (undefined: the top document); null when the frame cannot be reached. */
export type FrameSendLookup = (frameId: string | undefined) => Promise<Send | null>;

interface FrameTree {
  readonly frame?: { readonly id?: unknown; readonly parentId?: unknown };
  readonly childFrames?: ReadonlyArray<FrameTree>;
}

const MAX_FRAME_DEPTH = 8;
const FRAME_POINT_WORLD_NAME = "goat2-click-target-probe";

/** this = an iframe element. Maps a point of its document's viewport to the viewport of the document it shows. */
const POINT_INTO_FRAME_SCRIPT = `function(px, py) {
  var box = this.getBoundingClientRect();
  if (!(box.width > 0 && box.height > 0 && this.offsetWidth > 0 && this.offsetHeight > 0)) return null;
  var style = getComputedStyle(this);
  var scaleX = box.width / this.offsetWidth, scaleY = box.height / this.offsetHeight;
  var x = (px - box.left) / scaleX - this.clientLeft - (parseFloat(style.paddingLeft) || 0);
  var y = (py - box.top) / scaleY - this.clientTop - (parseFloat(style.paddingTop) || 0);
  return isFinite(x) && isFinite(y) ? { x: x, y: y } : null;
}`;

const readFrameTree = async (send: Send): Promise<FrameTree | undefined> =>
  ((await send("Page.getFrameTree", {})) as { readonly frameTree?: FrameTree } | null)?.frameTree;

export async function readTopFrameId(send: Send): Promise<string | null> {
  const id = (await readFrameTree(send))?.frame?.id;
  return typeof id === "string" && id.length > 0 ? id : null;
}

function parentIdOf(tree: FrameTree | undefined, frameId: string): string | null {
  const pending = tree ? [tree] : [];
  for (let node = pending.pop(); node !== undefined; node = pending.pop()) {
    if (node.frame?.id === frameId) return typeof node.frame.parentId === "string" ? node.frame.parentId : null;
    pending.push(...(node.childFrames ?? []));
  }
  return null;
}

async function pointIntoFrame(send: Send, parentFrameId: string, ownerNodeId: number, point: Point): Promise<Point | null> {
  const world = (await send("Page.createIsolatedWorld", { frameId: parentFrameId, worldName: FRAME_POINT_WORLD_NAME })) as { readonly executionContextId?: unknown } | null;
  if (typeof world?.executionContextId !== "number") return null;
  const resolved = (await send("DOM.resolveNode", { backendNodeId: ownerNodeId, executionContextId: world.executionContextId })) as { readonly object?: { readonly objectId?: unknown } } | null;
  const objectId = resolved?.object?.objectId;
  if (typeof objectId !== "string") return null;
  try {
    const mapped = (await send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: POINT_INTO_FRAME_SCRIPT,
      arguments: [{ value: point.x }, { value: point.y }],
      returnByValue: true,
      silent: true,
    })) as { readonly result?: { readonly value?: { readonly x?: unknown; readonly y?: unknown } | null } } | null;
    const value = mapped?.result?.value;
    return typeof value?.x === "number" && typeof value.y === "number" ? { x: value.x, y: value.y } : null;
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

/** Center of the node's box in the top-level viewport (child-frame senders translate quads there, OopifRouting.ts). */
async function topViewportCenter(send: Send, backendNodeId: number): Promise<Point | null> {
  const reply = (await send("DOM.getContentQuads", { backendNodeId })) as { readonly quads?: ReadonlyArray<ReadonlyArray<unknown>> } | null;
  const quad = reply?.quads?.[0];
  if (!quad || quad.length < 8 || !quad.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const [x1 = 0, y1 = 0, x2 = 0, y2 = 0, x3 = 0, y3 = 0, x4 = 0, y4 = 0] = quad;
  return { x: (x1 + x2 + x3 + x4) / 4, y: (y1 + y2 + y3 + y4) / 4 };
}

/**
 * Hit-tests the point in every document above the frame, from the top one down: each must hit the iframe element that
 * leads to the frame, so a parent page's dialog over the iframe counts as covering the target. "unknown" when a parent
 * document cannot be read.
 */
async function probeParentDocuments(sendFor: FrameSendLookup, topFrameId: string, frameId: string, point: Point): Promise<ClickTargetState> {
  const hops: Array<{ readonly send: Send; readonly parentFrameId: string; readonly ownerNodeId: number }> = [];
  for (let current = frameId; current !== topFrameId; ) {
    if (hops.length >= MAX_FRAME_DEPTH) return "unknown";
    const own = await sendFor(current);
    const parentFrameId = own ? parentIdOf(await readFrameTree(own), current) : null;
    const send = parentFrameId === null ? null : await sendFor(parentFrameId === topFrameId ? undefined : parentFrameId);
    if (parentFrameId === null || !send) return "unknown";
    const owner = (await send("DOM.getFrameOwner", { frameId: current })) as { readonly backendNodeId?: unknown } | null;
    if (typeof owner?.backendNodeId !== "number") return "unknown";
    hops.unshift({ send, parentFrameId, ownerNodeId: owner.backendNodeId });
    current = parentFrameId;
  }
  let at = point;
  for (const [index, hop] of hops.entries()) {
    const state = await probeClickTargetInIsolatedWorld(hop.send, { backendNodeId: hop.ownerNodeId, frameId: hop.parentFrameId }, at);
    // Scrolling the target clears a bar of its own document only: one of a parent document covers it like any layer.
    if (state === "occluded_by_sticky") return "occluded";
    if (state === "occluded" || state === "not_in_viewport") return state;
    if (state !== "visible") return "unknown";
    if (index === hops.length - 1) break;
    const next = await pointIntoFrame(hop.send, hop.parentFrameId, hop.ownerNodeId, at);
    if (!next) return "unknown";
    at = next;
  }
  return "visible";
}

/**
 * Read-only hit test before a click. The point is in top-level coordinates. A target in the top document is tested at
 * that point. A child-frame target is tested in two stages: first its parent documents at the point, then its box center
 * inside its own frame. A parent document that cannot be read leaves the answer to the second stage.
 */
export async function probeClickTargetAcrossFrames(
  sendFor: FrameSendLookup,
  target: { readonly backendNodeId: number; readonly frameId?: string },
  point: Point | null,
): Promise<ClickTargetState | "unavailable"> {
  const top = await sendFor(undefined);
  const topFrameId = top ? await readTopFrameId(top) : null;
  if (!top || topFrameId === null) return "unavailable";
  const { backendNodeId, frameId } = target;
  if (frameId === undefined || frameId === topFrameId) {
    return probeClickTargetInIsolatedWorld(top, { backendNodeId, frameId: topFrameId }, point);
  }
  const own = await sendFor(frameId);
  if (!own) return "unavailable";
  const at = point ?? (await topViewportCenter(own, backendNodeId).catch(() => null));
  const above = at ? await probeParentDocuments(sendFor, topFrameId, frameId, at).catch(() => "unknown" as const) : "unknown";
  if (above === "occluded" || above === "not_in_viewport") return above;
  return probeClickTargetInIsolatedWorld(own, { backendNodeId, frameId }, null);
}
