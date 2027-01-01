// Where typed input lands: the field a target names, whether the click that focuses it reaches it, and whether the
// keyboard goes to it afterwards.
import type { AgentTabRef, AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import type { Observation, ScrollOffset } from "../preview/automation/Observation.ts";
import { clickTargetBlocked } from "./ScreenTabClickTarget.ts";
import { quadCenter } from "./ScreenTabInput.ts";
import { isRefusal, refused, resolveTargetNode, toLayoutCssPoint, type ScreenTabOutcome, type ScreenTabTarget } from "./ScreenTabVerify.ts";
import type { FieldNode } from "./ScreenTabHumanEdits.ts";

type Point = { readonly x: number; readonly y: number };
export type TargetPoint = Point & { readonly backendNodeId?: number; readonly frameId?: string };
export type LandingBlock = Awaited<ReturnType<typeof clickTargetBlocked>>;

/** What a point can name for certain. A container around the point says nothing about what the point itself takes. */
const CONTROL_ROLES: ReadonlySet<string> = new Set(["canvas", "button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "option", "slider"]);

const FOCUS_READS = 5;
const FOCUS_READ_MS = 25;

const inFrame = (frameId: string | undefined) => (frameId !== undefined ? { frameId } : {});

/** Where a resolved node's center is now (it may have moved since it was resolved); a point target stays put. */
export async function readNodeCenter(lease: CdpLease, point: TargetPoint | FieldNode): Promise<TargetPoint | null> {
  if ("x" in point && point.backendNodeId === undefined) return point;
  const quads = await lease.send("DOM.getContentQuads", {
    backendNodeId: point.backendNodeId,
    ...inFrame(point.frameId),
  });
  if (isRefusal(quads)) return null;
  const list = quads.result["quads"];
  if (!Array.isArray(list)) return null;
  // No quads: the node has no box any more (it left the layout), so there is nothing to press on.
  const center = list.length > 0 ? quadCenter(list[0]) : null;
  return center ? { ...point, ...center } : null;
}

const lands = async (port: AutomationPort, tabRef: AgentTabRef, node: FieldNode, point: Point): Promise<boolean> => {
  const probed = await port.probeClickTarget?.(tabRef, node, { point: { x: point.x, y: point.y } });
  return probed !== undefined && !isRefusal(probed) && (probed.state === "visible" || probed.state === "via_label");
};

async function controlAtPoint(port: AutomationPort, tabRef: AgentTabRef, target: Extract<ScreenTabTarget, { kind: "point" }>): Promise<FieldNode | undefined> {
  const point = toLayoutCssPoint(port, tabRef, target.point);
  if (!point || typeof port.probeClickTarget !== "function") return undefined;
  const obs = await port.observe(tabRef, { internal: true });
  if (isRefusal(obs)) return undefined;
  const { scroll } = obs as Observation & { readonly scroll?: ScrollOffset };
  const x = point.x + (scroll?.x ?? 0), y = point.y + (scroll?.y ?? 0);
  const around = obs.elements
    .flatMap(({ bounds, ...el }) => (bounds && (el.field || CONTROL_ROLES.has(el.role)) ? [{ el, bounds }] : []))
    .filter(({ bounds: b }) => x >= b.x && x <= b.x + b.width && y >= b.y && y <= b.y + b.height)
    .toSorted((a, b) => a.bounds.width * a.bounds.height - b.bounds.width * b.bounds.height);
  for (const { el } of around) {
    const node = { backendNodeId: el.backendNodeId, ...inFrame(el.frameId) };
    if (await lands(port, tabRef, node, point)) return node;
  }
  return undefined;
}

/** The element a typed input goes to, so its kind is checked before any input. A point may name none. */
export async function resolveFieldNode(port: AutomationPort, tabRef: AgentTabRef, target: ScreenTabTarget): Promise<{ readonly node: FieldNode | undefined } | ScreenTabOutcome> {
  if (target.kind === "point") return { node: await controlAtPoint(port, tabRef, target) };
  const node = await resolveTargetNode(port, tabRef, target);
  return "kind" in node ? node : { node };
}

const activeTakesNoText = async (port: AutomationPort, tabRef: AgentTabRef): Promise<boolean> => {
  const active = await port.classifyEditableInput?.(tabRef);
  return active !== undefined && isRefusal(active) && active.reason === "field_mismatch";
};

/** What takes the text: the node that was named, or else what has the focus now. */
export async function textSurface(port: AutomationPort, tabRef: AgentTabRef, node?: FieldNode): Promise<string> {
  const read = port.classifyEditableInput?.(tabRef, node?.backendNodeId, node?.frameId !== undefined ? { frameId: node.frameId } : undefined);
  const surface = await read?.catch(() => undefined);
  return surface === undefined || isRefusal(surface) ? "native_input" : surface.kind;
}

/** Each character is a key of its own here. More than this would run into the deadline half typed. */
const MAX_CANVAS_CHARACTERS = 500;
const CANVAS_SURFACES: ReadonlySet<unknown> = new Set(["canvas", "native_input", "native_textarea", "rich_editor"]);

export interface CanvasInput {
  /** Nothing may be sent, the click neither. */
  readonly refusal?: ScreenTabOutcome;
  readonly lost: () => Promise<ScreenTabOutcome | null>;
  /** What takes the text: the canvas with keys, or the field that it opened. */
  readonly surface: () => string;
}

/** Typing at a canvas (canvas_focus.js): the node, or without one the canvas that has the keyboard. */
export async function canvasInput(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined, text: string, key: string): Promise<CanvasInput | undefined> {
  if ((await textSurface(port, tabRef, node)) !== "canvas") return undefined;
  let surface: string | undefined;
  const step = async (phase: "before" | "after" | "holds"): Promise<string | ScreenTabOutcome> => {
    const answer = await port.fieldStep?.(tabRef, node?.backendNodeId, { op: "canvas", key, phase, text: "", ...inFrame(node?.frameId) });
    if (answer !== undefined && isRefusal(answer)) return refused(answer.reason);
    const said = answer?.said ?? "gone";
    if (said === "ok" || CANVAS_SURFACES.has(said)) return said;
    return refused(said === "redaction_refused" ? said : "focus_mismatch");
  };
  const first = text.length > MAX_CANVAS_CHARACTERS ? refused("params_not_allowed") : await step("before");
  return {
    ...(typeof first === "string" ? {} : { refusal: first }),
    async lost() {
      const said = await step(surface === undefined ? "after" : "holds");
      if (typeof said !== "string") return said;
      surface ??= said;
      return null;
    },
    surface: () => surface ?? "canvas",
  };
}

/** What takes the text now that the click, if any, is done. A canvas that has the keyboard already is held to it in the same way. */
export async function surfaceNow(port: AutomationPort, tabRef: AgentTabRef, node: FieldNode | undefined, text: string, key: string, steps: { recheckFocus?: () => Promise<boolean> }, clicked: CanvasInput | undefined): Promise<string | ScreenTabOutcome> {
  if (clicked) return clicked.surface();
  const canvas = await canvasInput(port, tabRef, node, text, key);
  if (!canvas) return textSurface(port, tabRef, node);
  const lost = canvas.refusal ?? (await canvas.lost());
  steps.recheckFocus = async () => (await canvas.lost()) === null;
  return lost ?? canvas.surface();
}

/** An unverified named target must not deliver keys to the page's previous focus. */
export async function focusLost(port: AutomationPort, tabRef: AgentTabRef, point: TargetPoint, named: FieldNode | undefined, needsField: boolean, key: string, pin = false): Promise<ScreenTabOutcome | null> {
  const node = point.backendNodeId !== undefined ? { backendNodeId: point.backendNodeId, ...inFrame(point.frameId) } : named;
  if (pin && !node) return null;
  // A page may move the focus a moment after the click.
  for (let left = FOCUS_READS; ; left -= 1) {
    const probed = await port.actionProbe?.(tabRef, { ...node, readDialog: true, focus: { key, pin } });
    if (probed === undefined || isRefusal(probed)) return node ? refused(pin ? "field_mismatch" : "focus_mismatch") : null;
    if (probed.dialogOpen === true) return { kind: "unknown", reason: "lost_channel" };
    const { target } = probed;
    if (pin) return target?.exists ? null : refused("field_mismatch");
    const holds = node
      ? target?.exists && target.states?.includes("focused")
      : !needsField || !(await activeTakesNoText(port, tabRef));
    if (holds) return null;
    if (left <= 1) return refused("focus_mismatch");
    await new Promise((resolve) => setTimeout(resolve, FOCUS_READ_MS));
  }
}
