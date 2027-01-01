import type { PinchZoom, RedactionRect } from "./captureRedactionTypes.ts";
import type { CaptureRefusalDiagnostic } from "./ManagerErrors.ts";

export interface FrameTreeNode {
  readonly frame: { readonly id: string; readonly parentId?: string; readonly url?: string };
  readonly childFrames?: ReadonlyArray<FrameTreeNode>;
}

export interface DomNode {
  readonly backendNodeId: number;
  readonly frameId?: string;
  readonly shadowRootType?: string;
  readonly children?: ReadonlyArray<DomNode>;
  readonly shadowRoots?: ReadonlyArray<DomNode>;
  readonly contentDocument?: DomNode;
}

export interface FrameRecord {
  readonly frameId: string;
  readonly parentId: string | undefined;
  readonly sessionId: string | undefined;
  readonly url: string | undefined;
  /** The top frame of the tab: a failure here refuses the capture. */
  readonly isTop: boolean;
  /** True only after showOwner succeeded for this frame's element in its parent. */
  ownerShown: boolean;
  contextId: number | undefined;
  state: "pending" | "installed" | "verified" | "failed";
  rects: ReadonlyArray<RedactionRect>;
  paintRects: ReadonlyArray<RedactionRect>;
  childFramePad: Readonly<Record<string, number>>;
  childFrameRects: Readonly<Record<string, RedactionRect>>;
  childFrameScale: Readonly<Record<string, { readonly x: number; readonly y: number } | null>>;
  dpr: number | undefined;
  viewportWidth: number | undefined;
  viewportHeight: number | undefined;
  pinch: PinchZoom | undefined;
  hasRectGeometry: boolean;
  hiddenOwners: number;
  /** Anything in the frame is masked, rendered or not, as of its last check. */
  masked: boolean;
  /** The frame masks text or a field whose value a page could show elsewhere. */
  hides: boolean;
  couldTakeSecret: boolean;
  /** What main's decision hid in the frame, and in what kind of element: the first of a field, text and a frame. */
  hid: readonly [CaptureRefusalDiagnostic["category"], CaptureRefusalDiagnostic["elementRole"]] | undefined;
  changed: boolean;
  /** The frame changed before main decided about it, and that counts as harmless while no frame hides anything. */
  early: boolean;
  /** The frame has more text than was read (CAPTURE_TEXT_BUDGET_BYTES). */
  unread: boolean;
  exemptOrigin?: string | undefined;
  timeOrigin?: number | undefined;
  paintedTimestamp?: number | undefined;
}

export function hasFrameAncestorIn(
  frame: FrameRecord,
  frames: ReadonlyMap<string, FrameRecord>,
  set: ReadonlySet<string>,
): boolean {
  let cur: FrameRecord | undefined = frame;
  const visited = new Set<string>();
  while (cur && !cur.isTop && !visited.has(cur.frameId)) {
    if (set.has(cur.frameId)) return true;
    visited.add(cur.frameId);
    cur = cur.parentId !== undefined ? frames.get(cur.parentId) : undefined;
  }
  return false;
}

export function collectShadowRoots(
  rootNode: DomNode,
  topFrameId: string,
  frames: ReadonlyMap<string, FrameRecord>,
): Array<{ readonly frameId: string; readonly backendNodeId: number }> {
  const found: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
  const walk = (node: DomNode, frameId: string) => {
    for (const sr of node.shadowRoots ?? []) {
      if (sr.shadowRootType === "user-agent") continue;
      found.push({ frameId, backendNodeId: sr.backendNodeId });
      walk(sr, frameId);
    }
    for (const child of node.children ?? []) walk(child, frameId);
    if (node.contentDocument && typeof node.frameId === "string" && frames.has(node.frameId)) {
      walk(node.contentDocument, node.frameId);
    }
  };
  walk(rootNode, topFrameId);
  return found;
}

export function findNavigatedShownFrames(
  topFrameId: string | undefined,
  frames: ReadonlyMap<string, FrameRecord>,
  navigatedFrames: ReadonlySet<string>,
): { readonly top?: string; readonly shown: ReadonlyArray<string> } {
  if (topFrameId !== undefined && navigatedFrames.has(topFrameId)) return { top: topFrameId, shown: [] };
  const shown = [...frames.values()]
    .filter((frame) => !frame.isTop && frame.ownerShown && hasFrameAncestorIn(frame, frames, navigatedFrames))
    .map((frame) => frame.frameId);
  return { shown };
}
