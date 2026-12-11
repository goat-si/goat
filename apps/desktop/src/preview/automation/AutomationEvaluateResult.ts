// Bounded tab.evaluate() results: the page's value copied within node, depth and size caps, every string and key
// masked and admitted through the DeliverySession, and what the caps left out counted so a cut result says so.
import type { createDeliverySessions } from "./DeliverySession.ts";
import { refusal, type AutomationRefusal } from "./AutomationPort.ts";
import { DEFAULT_OBSERVATION_LIMITS, maskAndCapSlots, TRUNCATION_MARKER, type Slot } from "./Observation.ts";

const MAX_EVALUATE_RESULT_CHARS = 64_000;
const MAX_EVALUATE_KEY_CHARS = 256;
const MAX_EVALUATE_DEPTH = 32;
const MAX_EVALUATE_NODES = 4_096;

/** What a bounded evaluate result left out: string characters past the caps and values past the node or depth caps. */
export interface EvaluateTruncation {
  /** Characters of every string value before the caps (object keys not counted). */
  readonly totalChars: number;
  /** Characters of those strings that came back (cut markers not counted). */
  readonly returnedChars: number;
  /** Strings that came back cut or emptied. */
  readonly cutStrings: number;
  /** Array items, object entries and nested values dropped or replaced by null at the node or depth caps. */
  readonly omittedValues: number;
}

/** The reply fields of a cut evaluate result (tab.evaluate() then answers an explicit partial envelope). */
export function evaluateTruncationFields(cut: EvaluateTruncation | undefined): Record<string, number | boolean> {
  if (cut === undefined) return {};
  return {
    truncated: true,
    totalChars: cut.totalChars,
    returnedChars: cut.returnedChars,
    ...(cut.cutStrings > 0 ? { cutStrings: cut.cutStrings } : {}),
    ...(cut.omittedValues > 0 ? { omittedValues: cut.omittedValues } : {}),
  };
}

interface ObjectEntrySlot {
  key: string;
  value: BoundedNode;
}
type BoundedNode =
  | { readonly kind: "prim"; value: null | boolean | number }
  | { readonly kind: "str"; value: string }
  | { readonly kind: "arr"; items: BoundedNode[] }
  | { readonly kind: "obj"; entries: ObjectEntrySlot[] };

function toBoundedNode(value: unknown, depth: number, counter: { count: number; omitted: number }): BoundedNode {
  if (value === null || value === undefined) return { kind: "prim", value: null };
  if (typeof value === "boolean") return { kind: "prim", value };
  if (typeof value === "number") return { kind: "prim", value: Number.isFinite(value) ? value : null };
  if (typeof value === "string") return { kind: "str", value };
  if (depth >= MAX_EVALUATE_DEPTH || counter.count >= MAX_EVALUATE_NODES) {
    if (typeof value === "object") counter.omitted += 1;
    return { kind: "prim", value: null };
  }
  if (Array.isArray(value)) {
    const items: BoundedNode[] = [];
    for (let index = 0; index < value.length; index += 1) {
      if (counter.count >= MAX_EVALUATE_NODES) {
        counter.omitted += value.length - index;
        break;
      }
      counter.count += 1;
      items.push(toBoundedNode(value[index], depth + 1, counter));
    }
    return { kind: "arr", items };
  }
  if (typeof value === "object") {
    const entries: ObjectEntrySlot[] = [];
    const all = Object.entries(value as Record<string, unknown>);
    for (let index = 0; index < all.length; index += 1) {
      if (counter.count >= MAX_EVALUATE_NODES) {
        counter.omitted += all.length - index;
        break;
      }
      const [key, entry] = all[index] as [string, unknown];
      counter.count += 1;
      entries.push({ key, value: toBoundedNode(entry, depth + 1, counter) });
    }
    return { kind: "obj", entries };
  }
  return { kind: "prim", value: null };
}

/** Every string value node (keys excluded) with its text before masking and caps. */
function collectStrings(node: BoundedNode, out: Array<{ readonly node: { value: string }; readonly before: string }>): void {
  if (node.kind === "str") out.push({ node, before: node.value });
  else if (node.kind === "arr") for (const item of node.items) collectStrings(item, out);
  else if (node.kind === "obj") for (const entry of node.entries) collectStrings(entry.value, out);
}

function collectNodeSlots(node: BoundedNode, slots: Slot[]): void {
  if (node.kind === "str") {
    slots.push({
      get: () => node.value,
      set: (next) => {
        node.value = next;
      },
      max: DEFAULT_OBSERVATION_LIMITS.maxRunChars,
    });
    return;
  }
  if (node.kind === "arr") {
    for (const item of node.items) collectNodeSlots(item, slots);
    return;
  }
  if (node.kind === "obj") {
    for (const entry of node.entries) {
      slots.push({
        get: () => entry.key,
        set: (next) => {
          entry.key = next;
        },
        max: MAX_EVALUATE_KEY_CHARS,
      });
      collectNodeSlots(entry.value, slots);
    }
  }
}

function materializeNode(node: BoundedNode): unknown {
  if (node.kind === "prim" || node.kind === "str") return node.value;
  if (node.kind === "arr") return node.items.map(materializeNode);
  const out: Record<string, unknown> = {};
  for (const entry of node.entries) {
    Object.defineProperty(out, entry.key, {
      value: materializeNode(entry.value),
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return out;
}

export function maskAndAdmitJsonValue(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  value: unknown,
): { readonly value: unknown; readonly truncation?: EvaluateTruncation } | AutomationRefusal {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const counter = { count: 0, omitted: 0 };
  const root = toBoundedNode(value, 0, counter);
  const slots: Slot[] = [];
  collectNodeSlots(root, slots);
  const strings: Array<{ readonly node: { value: string }; readonly before: string }> = [];
  collectStrings(root, strings);
  let cutSlots = false;
  if (slots.length > 0) {
    cutSlots = maskAndCapSlots(slots, masking, MAX_EVALUATE_RESULT_CHARS).cut;
    const admitted = sessions.admit(threadKey, slots);
    if ("kind" in admitted) return admitted;
  }
  const materialized = materializeNode(root);
  if (Buffer.byteLength(JSON.stringify(materialized), "utf8") > MAX_EVALUATE_RESULT_CHARS) {
    return refusal("unavailable", "The evaluation result exceeded the size limit.");
  }
  if (!cutSlots && counter.omitted === 0) return { value: materialized };
  // What came back is partial: say how much, so a cut JSON or HTML string is never read as the whole.
  let totalChars = 0;
  let returnedChars = 0;
  let cutStrings = 0;
  for (const { node, before } of strings) {
    totalChars += before.length;
    const cut = (node.value === "" && before !== "") || (node.value.endsWith(TRUNCATION_MARKER) && !before.endsWith(TRUNCATION_MARKER));
    if (cut) cutStrings += 1;
    returnedChars += cut && node.value !== "" ? node.value.length - TRUNCATION_MARKER.length : node.value.length;
  }
  return { value: materialized, truncation: { totalChars, returnedChars, cutStrings, omittedValues: counter.omitted } };
}
