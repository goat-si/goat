// What CaptureRedaction.ts keeps about each frame of a tab while it captures it.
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
  /** What redactPng covers: rects, and where they were since the verification before (redactionDrift.ts). */
  paintRects: ReadonlyArray<RedactionRect>;
  childFramePad: Readonly<Record<string, number>>;
  childFrameRects: Readonly<Record<string, RedactionRect>>;
  childFrameScale: Readonly<Record<string, { readonly x: number; readonly y: number } | null>>;
  dpr: number | undefined;
  viewportWidth: number | undefined;
  viewportHeight: number | undefined;
  /** Where the visual viewport is while the page is pinch zoomed. */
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
  /** The frame changed text or a field after it was read. */
  changed: boolean;
  /** The frame changed before main decided about it, and that counts as harmless while no frame hides anything. */
  early: boolean;
  /** The frame has more text than was read (CAPTURE_TEXT_BUDGET_BYTES). */
  unread: boolean;
  /** Set while the frame is shown as it is (exemption): the origin its document named. */
  exemptOrigin?: string | undefined;
}
