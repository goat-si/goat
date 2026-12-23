// Paint-order occlusion culling (bounded disjoint-rect subtraction) and element state extraction
// for ObservationDraftBuilder.ts. Pure logic over CDP DOMSnapshot + AXNode shapes.
import type { ElementState, Rect } from "./Observation.ts";
import type { AxNode, DomSnapshot } from "./ObservationDraftBuilder.ts";

const MAX_OCCLUSION_OVERLAYS = 5_000;
const MAX_REMAINING_FRAGMENTS = 64;
const EPS = 0.5;

type SnapshotDoc = DomSnapshot["documents"][number];

function parseAlpha(bg: string): number {
  const s = bg.trim().toLowerCase();
  if (!s || s === "transparent" || s === "none") return 0;
  const rgba = /^rgba?\(([^)]+)\)$/.exec(s);
  if (!rgba) return 1;
  const body = rgba[1] ?? "";
  // Supports both comma syntax `rgba(r, g, b, a)` and CSS Color 4 slash syntax `rgb(r g b / a)`.
  const slashIdx = body.indexOf("/");
  if (slashIdx !== -1) {
    const raw = body.slice(slashIdx + 1).trim();
    const val = raw.endsWith("%") ? Number.parseFloat(raw) / 100 : Number.parseFloat(raw);
    return Number.isFinite(val) ? val : 1;
  }
  const parts = body.split(",").map((p) => p.trim());
  if (parts.length < 4) return 1;
  const raw = parts[3] ?? "1";
  const val = raw.endsWith("%") ? Number.parseFloat(raw) / 100 : Number.parseFloat(raw);
  return Number.isFinite(val) ? val : 1;
}

function parseOpacity(raw: string): number {
  if (!raw) return 1;
  const val = Number.parseFloat(raw);
  return Number.isFinite(val) ? val : 1;
}

function intersects(a: Rect, b: Rect): boolean {
  return (
    a.x < b.x + b.width - EPS &&
    a.x + a.width > b.x + EPS &&
    a.y < b.y + b.height - EPS &&
    a.y + a.height > b.y + EPS
  );
}

/** Subtracts `cut` from `base`, returning up to 4 non-overlapping remainder rectangles. */
function subtractOne(base: Rect, cut: Rect): Rect[] {
  if (!intersects(base, cut)) return [base];
  const bx1 = base.x;
  const by1 = base.y;
  const bx2 = base.x + base.width;
  const by2 = base.y + base.height;
  const cx1 = Math.max(bx1, cut.x);
  const cy1 = Math.max(by1, cut.y);
  const cx2 = Math.min(bx2, cut.x + cut.width);
  const cy2 = Math.min(by2, cut.y + cut.height);
  const out: Rect[] = [];
  if (cy1 - by1 > EPS) out.push({ x: bx1, y: by1, width: bx2 - bx1, height: cy1 - by1 });
  if (by2 - cy2 > EPS) out.push({ x: bx1, y: cy2, width: bx2 - bx1, height: by2 - cy2 });
  const midH = cy2 - cy1;
  if (midH > EPS) {
    if (cx1 - bx1 > EPS) out.push({ x: bx1, y: cy1, width: cx1 - bx1, height: midH });
    if (bx2 - cx2 > EPS) out.push({ x: cx2, y: cy1, width: bx2 - cx2, height: midH });
  }
  return out;
}

function isSameBranch(a: number, b: number, parentIndex: ReadonlyArray<number>): boolean {
  if (a === b) return true;
  let cur = a;
  let guard = 0;
  while (cur >= 0 && guard++ < 512) {
    if (cur === b) return true;
    cur = parentIndex[cur] ?? -1;
  }
  cur = b;
  guard = 0;
  while (cur >= 0 && guard++ < 512) {
    if (cur === a) return true;
    cur = parentIndex[cur] ?? -1;
  }
  return false;
}

/**
 * Computes the set of DOM node indices 100%-covered by higher paint-order opaque overlays
 * (fixed/sticky/absolute panels, modal dialogs, opaque iframes) outside their own DOM branch.
 */
export function computeOccludedNodes(input: {
  readonly doc: SnapshotDoc;
  readonly str: (index: number | undefined) => string;
  readonly styleOf: (node: number, styleIndex: number) => string;
  readonly tagOf: (node: number) => string;
  readonly attrsOf: (node: number) => Record<string, string>;
  readonly styleIndices: {
    readonly visibility: number;
    readonly pointerEvents: number;
    readonly opacity: number;
    readonly position: number;
    readonly backgroundColor: number;
  };
}): ReadonlySet<number> {
  const { doc, styleOf, tagOf, attrsOf, styleIndices } = input;
  const paintOrders = doc.layout.paintOrders;
  if (!paintOrders || paintOrders.length === 0) return new Set();
  const parentIndex = doc.nodes.parentIndex ?? [];
  const nodeTypes = doc.nodes.nodeType ?? [];

  interface LayoutEntry {
    readonly node: number;
    readonly paintOrder: number;
    readonly rect: Rect;
    readonly isOverlay: boolean;
  }

  const entries: LayoutEntry[] = [];
  const count = Math.min(doc.layout.nodeIndex.length, doc.layout.bounds.length, paintOrders.length);
  for (let at = 0; at < count; at++) {
    const node = doc.layout.nodeIndex[at];
    const po = paintOrders[at];
    const box = doc.layout.bounds[at];
    if (node === undefined || po === undefined || !box || box.length < 4) continue;
    const width = box[2] as number;
    const height = box[3] as number;
    if (!Number.isFinite(width) || !Number.isFinite(height) || width <= EPS || height <= EPS) continue;
    const rect: Rect = { x: box[0] as number, y: box[1] as number, width, height };
    const type = nodeTypes[node];
    let isOverlay = false;
    if (type === 1 && styleOf(node, styleIndices.visibility) !== "hidden") {
      const pe = styleOf(node, styleIndices.pointerEvents);
      const op = parseOpacity(styleOf(node, styleIndices.opacity));
      if (pe !== "none" && op > 0) {
        const pos = styleOf(node, styleIndices.position);
        const bgAlpha = parseAlpha(styleOf(node, styleIndices.backgroundColor));
        const tag = tagOf(node);
        const positioned = pos === "fixed" || pos === "sticky" || pos === "absolute";
        if ((positioned && bgAlpha > 0) || tag === "DIALOG" || tag === "IFRAME") {
          isOverlay = true;
        } else if (positioned) {
          const a = attrsOf(node);
          if (a["aria-modal"] === "true") isOverlay = true;
        }
      }
    }
    entries.push({ node, paintOrder: po, rect, isOverlay });
  }

  if (entries.length === 0) return new Set();
  // Sweep descending paintOrder so higher-painted overlays accumulate before lower targets.
  entries.sort((a, b) => b.paintOrder - a.paintOrder);

  const overlays: Array<{ readonly node: number; readonly paintOrder: number; readonly rect: Rect }> = [];
  const totalBoxesByNode = new Map<number, number>();
  const occludedBoxesByNode = new Map<number, number>();

  for (const entry of entries) {
    totalBoxesByNode.set(entry.node, (totalBoxesByNode.get(entry.node) ?? 0) + 1);
    if (overlays.length > 0) {
      let remaining: Rect[] = [entry.rect];
      let overflowed = false;
      for (const ov of overlays) {
        if (ov.paintOrder <= entry.paintOrder) continue;
        if (!intersects(entry.rect, ov.rect)) continue;
        if (isSameBranch(entry.node, ov.node, parentIndex)) continue;
        const next: Rect[] = [];
        for (const piece of remaining) {
          const parts = subtractOne(piece, ov.rect);
          for (const p of parts) next.push(p);
          if (next.length > MAX_REMAINING_FRAGMENTS) {
            overflowed = true;
            break;
          }
        }
        if (overflowed) break;
        remaining = next;
        if (remaining.length === 0) {
          occludedBoxesByNode.set(entry.node, (occludedBoxesByNode.get(entry.node) ?? 0) + 1);
          break;
        }
      }
    }
    if (entry.isOverlay && overlays.length < MAX_OCCLUSION_OVERLAYS) {
      overlays.push({ node: entry.node, paintOrder: entry.paintOrder, rect: entry.rect });
    }
  }
  const occluded = new Set<number>();
  for (const [node, total] of totalBoxesByNode) {
    if (total > 0 && occludedBoxesByNode.get(node) === total) {
      occluded.add(node);
    }
  }
  return occluded;
}

export function axPropertyValue(ax: AxNode | undefined, name: string): unknown {
  if (!ax?.properties) return undefined;
  for (const prop of ax.properties) {
    if (prop?.name === name) return prop.value?.value;
  }
  return undefined;
}

/** Collects active semantic, interaction, and visibility states for an observed element. */
export function collectElementStates(input: {
  readonly tag: string;
  readonly attrs: Record<string, string>;
  readonly ax: AxNode | undefined;
  readonly nativeChecked: boolean;
  readonly nativeSelected: boolean;
  readonly cursor: string;
  readonly bounds: Rect | undefined;
  readonly viewport: { readonly width: number; readonly height: number; readonly scrollX: number; readonly scrollY: number } | undefined;
  readonly occluded: boolean;
}): ElementState[] {
  const { tag, attrs, ax, nativeChecked, nativeSelected, cursor, bounds, viewport, occluded } = input;
  const states: ElementState[] = [];
  const add = (state: ElementState) => {
    if (!states.includes(state)) states.push(state);
  };

  if (attrs["disabled"] !== undefined || attrs["aria-disabled"] === "true" || axPropertyValue(ax, "disabled") === true) {
    add("disabled");
  }
  const axChecked = axPropertyValue(ax, "checked");
  if (nativeChecked || attrs["aria-checked"] === "true" || axChecked === "true" || axChecked === true) {
    add("checked");
  }
  const axPressed = axPropertyValue(ax, "pressed");
  if (attrs["aria-checked"] === "mixed" || attrs["aria-pressed"] === "mixed" || axChecked === "mixed" || axPressed === "mixed") {
    add("mixed");
  }
  const axExpanded = axPropertyValue(ax, "expanded");
  if (attrs["aria-expanded"] === "true" || axExpanded === true || (tag === "DETAILS" && attrs["open"] !== undefined)) {
    add("expanded");
  } else if (attrs["aria-expanded"] === "false" || axExpanded === false) {
    add("collapsed");
  }
  if (attrs["aria-pressed"] === "true" || axPressed === "true" || axPressed === true) {
    add("pressed");
  }
  if (nativeSelected || attrs["aria-selected"] === "true" || axPropertyValue(ax, "selected") === true) {
    add("selected");
  }
  if (axPropertyValue(ax, "focused") === true) {
    add("focused");
  }
  const ariaCurrent = attrs["aria-current"];
  if ((ariaCurrent !== undefined && ariaCurrent !== "" && ariaCurrent !== "false") || attrs["aria-selected"] === "true") {
    add("active");
  }
  if (cursor === "pointer") {
    add("pointer");
  }
  if (attrs["readonly"] !== undefined || attrs["aria-readonly"] === "true" || axPropertyValue(ax, "readonly") === true) {
    add("readonly");
  }
  if (attrs["required"] !== undefined || attrs["aria-required"] === "true" || axPropertyValue(ax, "required") === true) {
    add("required");
  }
  const ariaInvalid = attrs["aria-invalid"];
  const axInvalid = axPropertyValue(ax, "invalid");
  if (
    (ariaInvalid !== undefined && ariaInvalid !== "" && ariaInvalid !== "false") ||
    (typeof axInvalid === "string" && axInvalid !== "" && axInvalid !== "false") ||
    axInvalid === true
  ) {
    add("invalid");
  }
  if (attrs["aria-modal"] === "true" || axPropertyValue(ax, "modal") === true) {
    add("modal");
  }
  if (occluded) {
    add("occluded");
  }
  if (isOutsideViewport(bounds, viewport)) add("offscreen");
  return states;
}

/** Whether a box has no part inside the viewport; false when either is unknown. */
export function isOutsideViewport(
  bounds: Rect | undefined,
  viewport: { readonly width: number; readonly height: number; readonly scrollX: number; readonly scrollY: number } | undefined,
): boolean {
  if (bounds === undefined || viewport === undefined || viewport.width <= 0 || viewport.height <= 0) return false;
  const x = bounds.x - viewport.scrollX;
  const y = bounds.y - viewport.scrollY;
  return bounds.width <= 0 || bounds.height <= 0 || x + bounds.width <= 0 || y + bounds.height <= 0 || x >= viewport.width || y >= viewport.height;
}
