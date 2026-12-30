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

const EDITORS = ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,.CodeMirror,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";
/** What a point can name for certain. A container around the point says nothing about what the point itself takes. */
const CONTROL_ROLES: ReadonlySet<string> = new Set(["button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "option", "slider"]);

const inFrame = (frameId: string | undefined) => (frameId !== undefined ? { frameId } : {});

/** Where a resolved node's center is now (it may have moved since it was resolved); a point target stays put. */
export async function readNodeCenter<T extends TargetPoint>(
  lease: CdpLease,
  point: T,
): Promise<T | null> {
  if (point.backendNodeId === undefined) return point;
  const quads = await lease.send("DOM.getContentQuads", {
    backendNodeId: point.backendNodeId,
    ...inFrame(point.frameId),
  });
  if (isRefusal(quads)) return point;
  const list = quads.result["quads"];
  if (!Array.isArray(list)) return point;
  // No quads: the node has no box any more (it left the layout), so there is nothing to press on.
  const center = list.length > 0 ? quadCenter(list[0]) : null;
  return center ? { ...point, ...center } : null;
}

const lands = async (port: AutomationPort, tabRef: AgentTabRef, node: FieldNode, point: Point): Promise<boolean> => {
  const probed = await port.probeClickTarget?.(tabRef, node, { point: { x: point.x, y: point.y } });
  return probed !== undefined && !isRefusal(probed) && probed.state === "visible";
};

async function controlAtPoint(port: AutomationPort, tabRef: AgentTabRef, target: Extract<ScreenTabTarget, { kind: "point" }>): Promise<FieldNode | undefined> {
  const point = toLayoutCssPoint(port, tabRef, target.point);
  if (!point || typeof port.probeClickTarget !== "function") return undefined;
  const obs = await port.observe(tabRef);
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

const kindOf = async (port: AutomationPort, tabRef: AgentTabRef, node?: FieldNode): Promise<string | undefined> => {
  const answer = await port.classifyEditableInput?.(tabRef, node?.backendNodeId, inFrame(node?.frameId));
  return answer && (isRefusal(answer) ? answer.reason : answer.kind);
};

/** clickTargetBlocked for the click that focuses a field. The input catcher of a code editor lies under the text the
 * editor draws, so there a click on the editor counts. The focus check after the click tells one editor from another. */
export async function typingBlocked(port: AutomationPort, lease: CdpLease, tabRef: AgentTabRef, target: ScreenTabTarget, point: TargetPoint, deadline: number, probeOnly: boolean): Promise<LandingBlock> {
  const blocked = await clickTargetBlocked(port, lease, tabRef, target, point, deadline, probeOnly);
  if (blocked === null || point.backendNodeId === undefined) return blocked;
  if ((await kindOf(port, tabRef, { backendNodeId: point.backendNodeId, ...inFrame(point.frameId) })) !== "rich_editor") return blocked;
  const editor = await port.querySelector(tabRef, EDITORS);
  const taken = !isRefusal(editor) && editor.backendNodeId !== null && (await lands(port, tabRef, { backendNodeId: editor.backendNodeId }, point));
  return taken ? null : blocked;
}

/** Why no key may follow the click, or null. Only a text field is held to its own focus: a canvas or a custom control
 * may keep the focus elsewhere. An open dialog holds the page, and the caller reports it. */
export async function focusLost(port: AutomationPort, tabRef: AgentTabRef, point: TargetPoint, named: FieldNode | undefined, needsField: boolean): Promise<ScreenTabOutcome | null> {
  const node = point.backendNodeId !== undefined ? { backendNodeId: point.backendNodeId, ...inFrame(point.frameId) } : named;
  const probed = await port.actionProbe?.(tabRef, { ...node, readDialog: true });
  if (probed === undefined || isRefusal(probed) || probed.dialogOpen === true) return null;
  if (!node) return needsField && (await kindOf(port, tabRef)) === "field_mismatch" ? refused("focus_mismatch") : null;
  const { target } = probed;
  if (target === undefined || (target.exists && (target.filled === undefined || target.states?.includes("focused")))) return null;
  return refused("focus_mismatch");
}
