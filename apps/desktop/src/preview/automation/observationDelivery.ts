// What of a page an observation delivers. The whole page is masked first: a secret split over elements is only
// recognised while all of them are there.
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, TRUNCATION_MARKER, type Observation, type ObservationDraft, type ObservationLimits, type ObservationMasking, type ObservedElement } from "./Observation.ts";
import type { DomSnapshot } from "./ObservationDraftBuilder.ts";

const INTERACTIVE_ROLES: ReadonlySet<string> = new Set([
  "button",
  "link",
  "textbox",
  "searchbox",
  "combobox",
  "checkbox",
  "radio",
  "switch",
  "slider",
  "spinbutton",
  "tab",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "treeitem",
  "gridcell",
]);

const EVERYTHING: ObservationLimits = {
  ...DEFAULT_OBSERVATION_LIMITS,
  maxElements: Infinity,
  maxFrames: Infinity,
  maxSelected: Infinity,
  maxTextChars: Infinity,
};

export interface ObservationFilter {
  /** The nodes of the page's own document that a scope holds. */
  readonly scope?: ReadonlySet<number> | undefined;
  readonly interactiveOnly?: boolean | undefined;
  readonly fullPage?: boolean | undefined;
}

/** A node of the page's own document and everything below it, whether an observation shows it or not. */
export function nodesUnder(snapshot: DomSnapshot, rootBackendNodeId: number | null): ReadonlySet<number> {
  const nodes = snapshot.documents[0]?.nodes;
  const inside = new Set<number>();
  const ids = new Set<number>();
  if (rootBackendNodeId === null) return ids;
  // A snapshot lists a node before its children.
  nodes?.backendNodeId?.forEach((id, node) => {
    if (id !== rootBackendNodeId && !inside.has(nodes.parentIndex?.[node] ?? -1)) return;
    inside.add(node);
    ids.add(id);
  });
  return ids;
}

const isInteractive = (el: ObservedElement): boolean =>
  el.omitted === "sensitive" ||
  INTERACTIVE_ROLES.has(el.role) ||
  el.field !== undefined ||
  el.href !== undefined ||
  (el.states?.some((state) => state === "pointer" || state === "focused") ?? false);

export function maskThenFilter(draft: ObservationDraft, masking: ObservationMasking, limits: ObservationLimits, filter: ObservationFilter): Observation {
  const keyOf = (el: ObservedElement) => el.frameId + ":" + el.backendNodeId;
  const edge = new Set(draft.elements.filter((el) => el.edge).map(keyOf));
  const { url, title, dialog, recentAlerts, frames, elements } = finalizeObservation(draft, masking, EVERYTHING);
  const top = draft.frames[0]?.frameId;
  const kept = elements.filter((el) =>
    !edge.has(keyOf(el)) &&
    (!filter.scope || (el.frameId === top && filter.scope.has(el.backendNodeId))) &&
    (filter.interactiveOnly !== true || isInteractive(el)) &&
    (filter.fullPage !== false || !el.states?.includes("offscreen")));
  const masked = { ...draft, url, title, ...(dialog ? { dialog } : {}), ...(recentAlerts ? { recentAlerts } : {}), frames, elements: kept };
  const out = finalizeObservation({ ...masked, omittedCap: (draft.omittedCap ?? 0) + edge.size }, masking, limits);
  // Its own limit cuts a text the same way in every read, the shared budget does not.
  const alone = (text: string | undefined, max: number) => (text !== undefined && text.length > max ? text.slice(0, max) + TRUNCATION_MARKER : text);
  const cut = out.elements.findIndex((el, at) => {
    const whole = kept[at];
    return el.backendNodeId !== whole?.backendNodeId || el.name !== alone(whole.name, limits.maxNameChars) || el.text !== alone(whole.text, limits.maxRunChars) ||
      el.href !== alone(whole.href, limits.maxUrlChars) || JSON.stringify(el.field) !== JSON.stringify(whole.field);
  });
  return { ...out, wholeElements: cut < 0 ? out.elements.length : cut };
}
