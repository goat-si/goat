// Pure observation/log finalization: strips sensitive/cross-origin content, masks dynamic secrets
// and static redaction rules across joined slots (over-masks around split secrets, fails closed), and enforces caps.
import type { AgentTabRef } from "./AutomationPort.ts";
import { MIN_SECRET_LENGTH } from "./cookieValues.ts";
import type { ReadFlow } from "./observationFlow.ts";
import { elementSubtree, frameOfNode } from "./observationSubtree.ts";
import { isOutsideViewport } from "./ObservationElementMeta.ts";
import { dottedPattern, maskSecrets, type Cookies } from "./pageSecrets.ts";
import { isSensitiveOopifOrigin, type FenceOptions } from "../sensitiveOriginHosts.ts";

export { isSensitiveOopifOrigin };

export const OBSERVATION_VERSION = 1 as const;

export type OmitReason = "sensitive" | "cross_origin" | "closed_shadow" | "unresolved" | "cap" | "strict";

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface ObservedFrame {
  readonly frameId: string;
  readonly parentFrameId: string | null;
  readonly url?: string;
  readonly origin?: string;
  readonly name?: string;
  readonly id?: string;
  readonly bounds?: Rect;
  readonly frameAlias?: string;
  readonly omitted?: Extract<OmitReason, "cross_origin" | "unresolved">;
}

export const FIELD_KINDS = ["text", "password", "email", "number", "tel", "url", "search", "date", "textarea", "contenteditable", "select", "checkbox", "radio", "range", "file", "other"] as const;

/** Form control state; never carries typed text values. */
export interface FieldState {
  readonly kind: (typeof FIELD_KINDS)[number];
  readonly filled: boolean;
  readonly required?: boolean;
  readonly checked?: boolean;
  readonly selected?: ReadonlyArray<string>;
  readonly placeholder?: string;
}

export const ELEMENT_STATES = ["active", "checked", "mixed", "disabled", "expanded", "collapsed", "pressed", "selected", "focused", "pointer", "occluded", "offscreen", "readonly", "required", "invalid", "modal"] as const;
export type ElementState = (typeof ELEMENT_STATES)[number];

export interface ObservedElement {
  readonly frameId: string;
  readonly backendNodeId: number;
  readonly parentBackendNodeId: number | null;
  readonly role: string;
  readonly name?: string;
  readonly text?: string;
  readonly href?: string;
  readonly field?: FieldState;
  readonly states?: ReadonlyArray<ElementState>;
  readonly level?: number;
  readonly bounds?: Rect;
  readonly clip?: Rect;
  readonly stitchedRef?: string;
  readonly omitted?: OmitReason; readonly flow?: ReadFlow;
}

export interface Observation {
  readonly version: typeof OBSERVATION_VERSION;
  readonly ref: AgentTabRef;
  readonly surfaceGeneration: number;
  readonly url: string; readonly title: string; readonly contentType?: "application/pdf";
  readonly dialog?: ObservedDialog; readonly recentAlerts?: ReadonlyArray<string>;
  readonly frames: ReadonlyArray<ObservedFrame>;
  readonly scroll?: ScrollOffset;
  readonly elements: ReadonlyArray<ObservedElement>;
  /** How many of the first elements kept all their words when the shared text budget ran out. */
  readonly wholeElements?: number; readonly truncated: boolean; readonly part?: "main";
  readonly omitted: { readonly total: number; readonly byReason: Readonly<Partial<Record<OmitReason, number>>> };
  readonly limits: ObservationLimits;
}

export interface ObservedDialog { readonly seq?: number; readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string; }

export interface ObservationLimits {
  readonly maxElements: number;
  readonly maxTextChars: number;
  readonly maxFrames: number;
  readonly maxSelected: number;
  readonly maxNameChars: number;
  readonly maxRunChars: number;
  readonly maxUrlChars: number;
}

export const DEFAULT_OBSERVATION_LIMITS: ObservationLimits = {
  maxElements: 4096,
  maxFrames: 256,
  maxSelected: 64,
  maxTextChars: 100_000,
  maxNameChars: 1024,
  maxRunChars: 4096,
  maxUrlChars: 8192,
};
export const TRUNCATION_MARKER = "…[truncated]";

export interface ObservationDraft {
  readonly ref: AgentTabRef;
  readonly surfaceGeneration: number;
  readonly url: string; readonly title: string; readonly contentType?: "application/pdf";
  readonly dialog?: ObservedDialog; readonly recentAlerts?: ReadonlyArray<string>;
  readonly frames: ReadonlyArray<ObservedFrame>;
  readonly scroll?: ScrollOffset;
  readonly elements: ReadonlyArray<ObservedElement & { readonly sensitive?: boolean; readonly edge?: boolean }>;
  readonly omittedCap?: number;
}

export interface ObservationMasking {
  readonly maskDynamic: (text: string) => string;
  readonly redactText: (text: string) => string;
  readonly replacement: string;
  /** Raw lookahead past a slot cap so secrets starting before the cut are still masked whole. */
  readonly lookahead: number;
}

export function longestForm(value: string): number {
  let longest = Math.max(value.length, JSON.stringify(value).length);
  for (const encode of [encodeURIComponent, encodeURI, (text: string) => new URLSearchParams({ v: text }).toString().slice(2)])
    longest = Math.max(longest, encode(value.toWellFormed()).length);
  return longest;
}

export function buildObservationMasking(input: {
  readonly fieldValues: ReadonlyArray<string>;
  readonly cookies: Cookies;
  readonly redactText: (text: string) => string;
  readonly replacement: string;
}): ObservationMasking {
  const cookieForms = input.cookies.map((cookie) => cookie.value).filter((value) => value.length >= MIN_SECRET_LENGTH);
  const values = [...input.fieldValues, ...input.cookies.map((cookie) => cookie.value)];
  return {
    maskDynamic: maskSecrets(dottedPattern([...input.fieldValues, ...cookieForms]), input.cookies),
    redactText: input.redactText,
    replacement: input.replacement,
    lookahead: values.reduce((longest, value) => Math.max(longest, longestForm(value) + 16), MASK_LOOKAHEAD),
  };
}

/** One string the agent will read. readOnly: already delivered (the session's tail), checked but never changed. */
export type Slot = { readonly get: () => string; readonly set: (value: string) => void; readonly max: number; readonly readOnly?: boolean };

const STATES: ReadonlySet<string> = new Set(ELEMENT_STATES);
const KINDS: ReadonlySet<string> = new Set(FIELD_KINDS);
const DIALOG_TYPES: ReadonlySet<string> = new Set(["alert", "confirm", "prompt", "beforeunload"]);
// Every non-masked string field is validated against a closed allowlist or protocol ID pattern.
const FRAME_ID = /^[0-9A-Za-z._-]{1,64}$/;
const FRAME_ALIAS = /^f[1-9]\d{0,4}$/;
export const STITCHED_REF_PATTERN = /^f[1-9]\d{0,4}e[1-9]\d{0,9}$/;
const kindOf = (kind: string): FieldState["kind"] => (KINDS.has(kind) ? (kind as FieldState["kind"]) : "other");

function safeFrameOrigin(raw: string | undefined): string | undefined {
  if (!raw) return undefined;
  try {
    const parsed = new URL(raw);
    if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.origin === "null") return undefined;
    return parsed.origin;
  } catch {
    return undefined;
  }
}

function validRect(rect: Rect | undefined): Rect | undefined {
  if (!rect) return undefined;
  const { x, y, width, height } = rect;
  return Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(width) && Number.isFinite(height)
    ? { x, y, width, height }
    : undefined;
}

/** Closed role allowlist (unrecognized page-chosen roles become "generic" so unmasked strings cannot leak). */
export const ARIA_ROLES: ReadonlySet<string> = new Set([
  "alert", "alertdialog", "application", "article", "banner", "blockquote", "button", "caption", "cell", "checkbox",
  "code", "columnheader", "combobox", "complementary", "contentinfo", "definition", "deletion", "dialog", "directory",
  "document", "emphasis", "feed", "figure", "form", "generic", "grid", "gridcell", "group", "heading", "img", "image",
  "insertion", "link", "list", "listbox", "listitem", "log", "main", "marquee", "math", "menu", "menubar", "menuitem",
  "menuitemcheckbox", "menuitemradio", "meter", "navigation", "none", "note", "option", "paragraph", "presentation",
  "progressbar", "radio", "radiogroup", "region", "row", "rowgroup", "rowheader", "scrollbar", "search", "searchbox",
  "separator", "slider", "spinbutton", "status", "strong", "subscript", "superscript", "switch", "tab", "table",
  "tablist", "tabpanel", "term", "textbox", "time", "timer", "toolbar", "tooltip", "tree", "treegrid", "treeitem",
  "StaticText", "LineBreak", "text", "iframe", "Iframe", "RootWebArea", "WebArea", "LabelText", "ListMarker", "canvas",
]);
const DATA_URL = /data:([\w.+-]+\/[\w.+-]+)?[^\s"'<>)]*/gi;
const stripDataUrls = (text: string) => text.replace(DATA_URL, (_, type: string | undefined) => `data:${type ?? ""},…`);

export function finalizeObservation(
  draft: ObservationDraft,
  masking: ObservationMasking,
  limits: ObservationLimits = DEFAULT_OBSERVATION_LIMITS,
  options: { readonly strict?: boolean } = {},
): Observation {
  const byReason: Partial<Record<OmitReason, number>> = {}; let truncated = false;
  const count = (reason: OmitReason) => (byReason[reason] = (byReason[reason] ?? 0) + 1);
  if (typeof draft.omittedCap === "number" && draft.omittedCap > 0) {
    truncated = true;
    byReason.cap = Math.floor(draft.omittedCap);
  }

  const cappedFrames = draft.frames.length - Math.min(draft.frames.length, limits.maxFrames);
  if (cappedFrames > 0) {
    truncated = true;
    byReason.cap = (byReason.cap ?? 0) + cappedFrames;
  }
  const frames = draft.frames.slice(0, limits.maxFrames).filter((frame) => {
    const valid = FRAME_ID.test(frame.frameId) && (frame.parentFrameId === null || FRAME_ID.test(frame.parentFrameId));
    if (!valid) count("unresolved");
    return valid;
  }).map((frame): { -readonly [K in keyof ObservedFrame]: ObservedFrame[K] } => {
    const safeBounds = validRect(frame.bounds);
    const origin = safeFrameOrigin(frame.origin) ?? safeFrameOrigin(frame.url);
    if (frame.omitted !== undefined) {
      count(frame.omitted);
      return {
        frameId: frame.frameId,
        parentFrameId: frame.parentFrameId,
        ...(origin !== undefined ? { origin } : {}),
        ...(frame.name !== undefined && frame.name.length > 0 ? { name: frame.name } : {}),
        ...(frame.id !== undefined && frame.id.length > 0 ? { id: frame.id } : {}),
        ...(safeBounds ? { bounds: safeBounds } : {}),
        omitted: frame.omitted,
      };
    }
    return {
      frameId: frame.frameId,
      parentFrameId: frame.parentFrameId,
      ...(frame.url !== undefined ? { url: frame.url } : {}),
      ...(origin !== undefined && frame.origin !== undefined ? { origin } : {}),
      ...(frame.name !== undefined && frame.name.length > 0 ? { name: frame.name } : {}),
      ...(frame.id !== undefined && frame.id.length > 0 ? { id: frame.id } : {}),
      ...(safeBounds ? { bounds: safeBounds } : {}),
      ...(frame.frameAlias && FRAME_ALIAS.test(frame.frameAlias) ? { frameAlias: frame.frameAlias } : {}),
    };
  });
  const omittedFrames = new Set(frames.filter((frame) => frame.omitted !== undefined).map((frame) => frame.frameId));
  const knownFrames = new Set(frames.map((frame) => frame.frameId));

  type Mutable = { -readonly [K in keyof ObservedElement]: ObservedElement[K] };
  const elements: Mutable[] = [];
  for (let index = 0; index < draft.elements.length; index++) {
    if (elements.length >= limits.maxElements || index >= limits.maxElements * MAX_INSPECTED_FACTOR) {
      truncated = true;
      byReason.cap = (byReason.cap ?? 0) + (draft.elements.length - index);
      break;
    }
    const element = draft.elements[index] as ObservationDraft["elements"][number];
    if (!knownFrames.has(element.frameId) || omittedFrames.has(element.frameId)) {
      count(omittedFrames.has(element.frameId) ? "cross_origin" : cappedFrames > 0 ? "cap" : "unresolved");
      continue;
    }
    const base: Mutable = {
      frameId: element.frameId,
      backendNodeId: element.backendNodeId,
      parentBackendNodeId: element.parentBackendNodeId,
      role: ARIA_ROLES.has(element.role) ? element.role : "generic",
    };
    if (element.states) base.states = element.states.filter((state) => STATES.has(state));
    if (typeof element.level === "number" && Number.isInteger(element.level) && element.level >= 1 && element.level <= 6) base.level = element.level;
    if (element.bounds) base.bounds = element.bounds;
    if (element.clip) base.clip = element.clip;
    if (element.stitchedRef && STITCHED_REF_PATTERN.test(element.stitchedRef)) base.stitchedRef = element.stitchedRef;
    if (element.sensitive || element.omitted === "sensitive") {
      count("sensitive");
      base.omitted = "sensitive";
      if (element.field) base.field = { kind: kindOf(element.field.kind), filled: element.field.filled, ...(element.field.required !== undefined ? { required: element.field.required } : {}) };
      elements.push(base);
      continue;
    }
    // Strict mode (after a history reset until navigation): fields/editables omit all text and state text.
    if (options.strict && (element.field !== undefined || element.role === "textbox" || element.role === "searchbox" || element.role === "combobox")) {
      count("strict");
      base.omitted = "strict";
      if (element.field) base.field = { kind: kindOf(element.field.kind), filled: element.field.filled };
      elements.push(base);
      continue;
    }
    if (element.omitted !== undefined) {
      count(element.omitted);
      base.omitted = element.omitted;
      elements.push(base);
      continue;
    }
    if (element.name !== undefined) base.name = element.name;
    if (element.text !== undefined) base.text = element.text;
    if (element.href !== undefined) base.href = element.href;
    if (element.flow) base.flow = element.flow;
    if (element.field) {
      const { kind, filled, required, checked, selected, placeholder } = element.field;
      base.field = { kind: kindOf(kind), filled, ...(required !== undefined ? { required } : {}), ...(checked !== undefined ? { checked } : {}), ...(selected ? { selected: selected.slice(0, limits.maxSelected) } : {}), ...(typeof placeholder === "string" && placeholder !== "" ? { placeholder } : {}) };
      if (selected && selected.length > limits.maxSelected) truncated = true;
    }
    elements.push(base);
  }

  const out: { url: string; title: string; dialog?: { seq?: number; type: ObservedDialog["type"]; message: string }; recentAlerts?: string[] } = { url: draft.url, title: draft.title };
  if (draft.dialog) out.dialog = { ...(typeof draft.dialog.seq === "number" ? { seq: draft.dialog.seq } : {}), type: DIALOG_TYPES.has(draft.dialog.type) ? draft.dialog.type : "alert", message: draft.dialog.message };
  if (draft.recentAlerts && draft.recentAlerts.length > 0) out.recentAlerts = draft.recentAlerts.slice(-4).map((m) => String(m));
  const slots: Slot[] = [{ get: () => out.title, set: (v) => (out.title = v), max: limits.maxNameChars }, { get: () => out.url, set: (v) => (out.url = v), max: limits.maxUrlChars }];
  const dialog = out.dialog; if (dialog) slots.push({ get: () => dialog.message, set: (v) => (dialog.message = v), max: limits.maxRunChars });
  const alerts = out.recentAlerts; if (alerts) alerts.forEach((_, idx) => slots.push({ get: () => alerts[idx] as string, set: (v) => (alerts[idx] = v), max: limits.maxNameChars }));
  for (const frame of frames) {
    if (frame.url !== undefined) slots.push({ get: () => frame.url as string, set: (value) => (frame.url = value), max: limits.maxUrlChars });
    if (frame.origin !== undefined) slots.push({ get: () => frame.origin as string, set: (value) => (frame.origin = value), max: limits.maxUrlChars });
    if (frame.name !== undefined) slots.push({ get: () => frame.name as string, set: (value) => (frame.name = value), max: limits.maxNameChars });
    if (frame.id !== undefined) slots.push({ get: () => frame.id as string, set: (value) => (frame.id = value), max: limits.maxNameChars });
  }
  const maxFor = { name: limits.maxNameChars, text: limits.maxRunChars, href: limits.maxUrlChars } as const;
  for (const element of elements) {
    for (const key of ["name", "text", "href"] as const)
      if (element[key] !== undefined)
        slots.push({ get: () => element[key] as string, set: (value) => (element[key] = value), max: maxFor[key] });
    const selected = element.field?.selected;
    if (selected && element.field) {
      const labels = [...selected];
      const field = element.field;
      element.field = { ...field, selected: labels };
      labels.forEach((_, index) => slots.push({ get: () => labels[index] as string, set: (value) => (labels[index] = value), max: limits.maxNameChars }));
    }
    const hint: { -readonly [K in keyof FieldState]: FieldState[K] } | undefined = element.field?.placeholder !== undefined ? { ...element.field } : undefined;
    if (hint) { element.field = hint; slots.push({ get: () => hint.placeholder as string, set: (value) => (hint.placeholder = value), max: limits.maxNameChars }); }
  }
  if (maskAndCapSlots(slots, masking, limits.maxTextChars).cut) truncated = true;

  const total = Object.values(byReason).reduce((sum, each) => sum + (each ?? 0), 0);
  return {
    version: OBSERVATION_VERSION,
    ref: draft.ref,
    surfaceGeneration: draft.surfaceGeneration,
    url: out.url,
    title: out.title,
    ...(draft.contentType === "application/pdf" ? { contentType: "application/pdf" as const } : {}),
    ...(out.dialog ? { dialog: out.dialog } : {}), ...(out.recentAlerts && out.recentAlerts.length > 0 ? { recentAlerts: out.recentAlerts } : {}),
    frames,
    ...(draft.scroll && Number.isFinite(draft.scroll.x) && Number.isFinite(draft.scroll.y) ? { scroll: { x: draft.scroll.x, y: draft.scroll.y } } : {}),
    elements,
    truncated,
    omitted: { total, byReason },
    limits,
  };
}

// Masks before capping so truncation never leaves an unmasked secret prefix behind.
export function maskAndCapSlots(
  slots: ReadonlyArray<Slot>,
  masking: ObservationMasking,
  totalChars: number,
): { readonly cut: boolean; readonly emptied: ReadonlySet<Slot> } {
  const mask = (text: string) => masking.redactText(masking.maskDynamic(text));
  const lookahead = Math.max(MASK_LOOKAHEAD, masking.lookahead);
  let cut = false, raw = 0;
  const emptied = new Set<Slot>();
  for (const slot of slots) {
    const clean = stripDataUrls(slot.get()), least = slot.max + lookahead;
    if (raw > totalChars + lookahead) {
      emptied.add(slot);
      slot.set("");
      continue;
    }
    let size = least, masked = mask(clean.slice(0, size)); raw += Math.min(clean.length, least);
    while (size < clean.length && size < least * 8 && masked.length < least) masked = mask(clean.slice(0, (size *= 2)));
    // A secret that the cut goes through is not recognised, so what stands close to the cut goes too.
    if (size >= clean.length) slot.set(masked); else { slot.set(masked.slice(0, -lookahead) + TRUNCATION_MARKER); cut = true; }
  }
  maskAcrossSlots(slots, mask, masking.replacement);
  let budget = totalChars;
  for (const slot of slots) {
    if (emptied.has(slot)) { cut = true; continue; }
    if (budget === 0) {
      emptied.add(slot);
      slot.set("");
      cut = true;
      continue;
    }
    let value = slot.get();
    if (value.length > slot.max) {
      value = value.slice(0, slot.max) + TRUNCATION_MARKER;
      cut = true;
    }
    if (value.length > budget) {
      value = value.slice(0, budget) + TRUNCATION_MARKER;
      cut = true;
      budget = 0;
    } else budget -= value.length;
    slot.set(value);
  }
  return { cut, emptied };
}

const MAX_JOIN_ROUNDS = 8;
export const MASK_LOOKAHEAD = 4096;

/** Which of these texts hold a part of what masking changes in them once they are joined, and where the last change starts. */
export function joinedHits(values: ReadonlyArray<string>, separator: string | ((next: number) => string), mask: (text: string) => string, replacement: string, maxParts = Infinity): { readonly hits: ReadonlyArray<number>; readonly last: number } {
  const markers = [replacement, "••••••••", "[redacted]"].filter((m) => m.length > 0);
  const splitRe = new RegExp(markers.map((m) => m.replace(/[.*+?^\${}()|[\]\\]/g, "\\$&")).join("|"), "g");
  // Insert a space after any slot ending with a redaction marker in "" join so value-run regexes cannot cascade.
  const parts: string[] = [], starts: number[] = []; let length = 0;
  values.forEach((value, at) => {
    const given = at === 0 ? "" : typeof separator === "string" ? separator : separator(at);
    const gap = at > 0 && given === "" && markers.some((m) => values[at - 1]?.endsWith(m)) ? " " : given;
    starts.push(length + gap.length); parts.push(gap, value); length += gap.length + value.length;
  });
  const joined = parts.join("");
  const masked = mask(joined);
  if (masked === joined) return { hits: [], last: -1 };
  let start = 0, endJoined = joined.length, endMasked = masked.length;
  while (start < joined.length && start < masked.length && joined[start] === masked[start]) start++;
  while (endJoined > start && endMasked > start && joined[endJoined - 1] === masked[endMasked - 1]) { endJoined--; endMasked--; }
  // Isolate disjoint changed spans via unique unchanged inter-marker anchors (fail closed to [start, endJoined)).
  const spans: Array<readonly [number, number]> = [];
  const kept = endJoined > start ? masked.slice(start, endMasked).split(splitRe) : [];
  const jSlice = joined.slice(start, endJoined); let jCursor = 0, spanStart = 0;
  for (const seg of kept.slice(1, -1).slice(0, maxParts)) {
    const pos = seg.length >= 4 ? jSlice.indexOf(seg, jCursor) : -1;
    if (pos === -1 || jSlice.indexOf(seg) !== pos || jSlice.indexOf(seg, pos + 1) !== -1) continue;
    spans.push([start + spanStart, start + pos]); jCursor = spanStart = pos + seg.length;
  }
  spans.push([start + spanStart, endJoined]);
  const isHit = (from: number, to: number) => spans.some(([s, e]) => (e > s ? from < e && to > s : from <= s && s <= to));
  return { hits: starts.flatMap((from, at) => (isHit(from, from + (values[at] as string).length) ? [at] : [])), last: starts.findLastIndex((from) => from <= start + spanStart) };
}

/** Re-masks joined slots to catch secrets split across slots; fails closed by replacing all writable slots after MAX_JOIN_ROUNDS. */
export function maskAcrossSlots(slots: ReadonlyArray<Slot>, mask: (text: string) => string, replacement: string): void {
  for (let round = 0; round < MAX_JOIN_ROUNDS; round++) {
    let changed = false;
    for (const separator of ["", " "])
      for (const index of joinedHits(slots.map((slot) => slot.get()), separator, mask, replacement).hits) {
        const slot = slots[index] as Slot;
        if (slot.get() !== replacement && !slot.readOnly) { slot.set(replacement); changed = true; }
      }
    if (!changed) return;
  }
  for (const slot of slots) if (!slot.readOnly) slot.set(replacement);
}

export const LOGS_VERSION = 1 as const;

export const LOG_KINDS = ["console.log", "console.info", "console.warn", "console.error", "console.debug", "exception", "network_failed"] as const;
export type LogKind = (typeof LOG_KINDS)[number];
const LOG_KIND_SET: ReadonlySet<string> = new Set(LOG_KINDS);

export interface LogEntry {
  readonly seq: number;
  readonly timestamp: number;
  readonly kind: LogKind;
  readonly text: string;
  readonly network?: { readonly method: string; readonly status?: number; readonly url: string };
}

export interface Logs {
  readonly version: typeof LOGS_VERSION;
  readonly ref: AgentTabRef;
  readonly entries: ReadonlyArray<LogEntry>;
  readonly next: number;
  readonly truncated: boolean;
  readonly dropped: number;
  readonly omitted: number;
}

export interface LogsLimits {
  readonly maxEntries: number;
  readonly maxTextChars: number;
  readonly maxEntryChars: number;
  readonly maxUrlChars: number;
}

export const DEFAULT_LOGS_LIMITS: LogsLimits = { maxEntries: 100, maxTextChars: 24_000, maxEntryChars: 2048, maxUrlChars: 2048 };

export const MAX_INSPECTED_FACTOR = 4;

export const LOG_BUFFER = 600;

export const HTTP_METHODS: ReadonlySet<string> = new Set(["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "CONNECT", "TRACE"]);

/** Strips credentials, query values, and fragment from a log URL (unparsable or oversized -> ""). */
export function scrubLogUrl(raw: string, maxChars: number = DEFAULT_LOGS_LIMITS.maxUrlChars): string {
  if (raw.length > maxChars) return "";
  try {
    const url = new URL(raw);
    url.username = "";
    url.password = "";
    url.hash = "";
    const keys = [...url.searchParams.keys()];
    url.search = keys.length > 0 ? "?" + keys.map((key) => `${encodeURIComponent(key)}=`).join("&") : "";
    return url.toString();
  } catch {
    return "";
  }
}

const URL_IN_TEXT = /\b[a-z][a-z0-9+.-]*:\/\/[^\s()<>"'`]+/gi;
const LINE_COL = /(:\d+){1,2}$/;

/** Scrubs URLs embedded in log/stack text (e.g. presigned query signatures), preserving trailing :line:col when query-free. */
export function scrubUrlsInText(text: string, maxUrlChars: number = DEFAULT_LOGS_LIMITS.maxUrlChars): string {
  return text.replace(URL_IN_TEXT, (found) => {
    // Only keep :line:col when there is no query/fragment so query values cannot leak.
    const tail = LINE_COL.exec(found)?.[0] ?? "";
    const location = tail && !/[?#]/.test(found.slice(0, -tail.length)) ? tail : "";
    const base = location ? found.slice(0, -location.length) : found;
    const scrubbed = scrubLogUrl(base, maxUrlChars);
    return (scrubbed === "" ? "[url]" : scrubbed) + location;
  });
}

export function finalizeLogs(
  input: {
    readonly ref: AgentTabRef;
    readonly entries: ReadonlyArray<LogEntry>;
    readonly dropped: number;
    readonly since: number;
    readonly sinceTimestampMs?: number;
  },
  masking: ObservationMasking,
  limits: LogsLimits = DEFAULT_LOGS_LIMITS,
): Logs {
  const buffer = input.entries.length > LOG_BUFFER ? input.entries.slice(-LOG_BUFFER) : input.entries;
  const fresh = buffer
    .filter((entry) => {
      if (input.sinceTimestampMs !== undefined && entry.timestamp < input.sinceTimestampMs) return false;
      return entry.seq > input.since;
    })
    .toSorted((a, b) => a.seq - b.seq);
  const picked = fresh.slice(0, limits.maxEntries);
  let omitted = fresh.length - picked.length;
  type Mutable = { seq: number; timestamp: number; kind: LogKind; text: string; network?: { method: string; status?: number; url: string } };
  const entries: Mutable[] = picked.map((entry) => {
    const out: Mutable = { seq: entry.seq, timestamp: entry.timestamp, kind: LOG_KIND_SET.has(entry.kind) ? entry.kind : "console.log", text: scrubUrlsInText(entry.text, limits.maxUrlChars) };
    if (entry.network) {
      const method = entry.network.method.toUpperCase();
      out.network = { method: HTTP_METHODS.has(method) ? method : "OTHER", url: scrubLogUrl(entry.network.url, limits.maxUrlChars) };
      if (typeof entry.network.status === "number" && Number.isInteger(entry.network.status)) out.network.status = entry.network.status;
    }
    return out;
  });
  const slots: Slot[] = [];
  const entrySlots: Slot[] = [];
  for (const entry of entries) {
    const textSlot: Slot = { get: () => entry.text, set: (value) => (entry.text = value), max: limits.maxEntryChars };
    entrySlots.push(textSlot);
    slots.push(textSlot);
    const network = entry.network;
    if (network) slots.push({ get: () => network.url, set: (value) => (network.url = value), max: limits.maxUrlChars });
  }
  const textSlots = new Map<Mutable, Slot>();
  entries.forEach((entry, index) => textSlots.set(entry, entrySlots[index] as Slot));
  const capped = maskAndCapSlots(slots, masking, limits.maxTextChars);
  const truncated = capped.cut || omitted > 0;
  const kept = entries.filter((entry) => !capped.emptied.has(textSlots.get(entry) as Slot));
  omitted += entries.length - kept.length;
  const last = kept.at(-1);
  return {
    version: LOGS_VERSION,
    ref: input.ref,
    entries: kept,
    next: last ? last.seq : input.since,
    truncated,
    dropped: input.dropped + (input.entries.length - buffer.length),
    omitted,
  };
}

type Writable = Record<string, unknown>;
const slotOf = (holder: Writable, key: string, max: number): Slot => ({
  get: () => holder[key] as string,
  set: (value) => (holder[key] = value),
  max,
});

export function observationSlots(observation: Observation): Slot[] {
  const root = observation as unknown as Writable;
  const slots: Slot[] = [slotOf(root, "title", Infinity), slotOf(root, "url", Infinity)];
  if (observation.dialog) slots.push(slotOf(observation.dialog as unknown as Writable, "message", Infinity));
  if (observation.recentAlerts) observation.recentAlerts.forEach((_, index) => slots.push(slotOf(observation.recentAlerts as unknown as Writable, String(index), Infinity)));
  for (const frame of observation.frames) {
    if (frame.url !== undefined) slots.push(slotOf(frame as unknown as Writable, "url", Infinity));
    if (frame.origin !== undefined) slots.push(slotOf(frame as unknown as Writable, "origin", Infinity));
    if (frame.name !== undefined) slots.push(slotOf(frame as unknown as Writable, "name", Infinity));
    if (frame.id !== undefined) slots.push(slotOf(frame as unknown as Writable, "id", Infinity));
  }
  for (const element of observation.elements) {
    for (const key of ["name", "text", "href"] as const)
      if (element[key] !== undefined) slots.push(slotOf(element as unknown as Writable, key, Infinity));
    const selected = element.field?.selected;
    if (selected) selected.forEach((_, index) => slots.push(slotOf(selected as unknown as Writable, String(index), Infinity)));
    if (element.field?.placeholder !== undefined) slots.push(slotOf(element.field as unknown as Writable, "placeholder", Infinity));
  }
  return slots;
}

export function logsSlots(logs: Logs): Slot[] {
  const slots: Slot[] = [];
  for (const entry of logs.entries) {
    slots.push(slotOf(entry as unknown as Writable, "text", Infinity));
    if (entry.network) slots.push(slotOf(entry.network as unknown as Writable, "url", Infinity));
  }
  return slots;
}

export const OOPIF_MIN_EDGE = 10;
export const OOPIF_MAX_IFRAMES = 100;
export const OOPIF_MAX_DEPTH = 5;

export function formatStitchedRef(frameIndex: number, backendNodeId: number): string {
  return `f${frameIndex}e${backendNodeId}`;
}

export interface OopifTargetDescriptor {
  readonly sessionId: string;
  readonly targetId: string;
  readonly frameId: string;
  readonly parentFrameId: string | null;
  readonly parentSessionId?: string;
  readonly type: string;
  readonly url: string;
  readonly depth: number;
  readonly name?: string;
  readonly id?: string;
  readonly bounds?: Rect;
  readonly scale?: { readonly x: number; readonly y: number };
}

export interface ScrollOffset {
  readonly x: number;
  readonly y: number;
}

interface FrameRead {
  readonly elements: ReadonlyArray<ObservedElement & { readonly sensitive?: boolean }>;
  readonly frames?: ReadonlyArray<ObservedFrame>;
  readonly scroll?: ScrollOffset;
}

/**
 * Leaves the frames inside a child frame that stay closed, and the frames below them, as omissions without content. Sharing
 * the origin of an ordinary frame does not make its checkout or sign-in page one.
 */
function withholdFencedSubframes(read: FrameRead, rootId: string, fence: FenceOptions): FrameRead {
  const parents = new Map((read.frames ?? []).map((frame) => [frame.frameId, frame.parentFrameId]));
  const isFenced = ({ frameId, url }: ObservedFrame): boolean =>
    frameId !== rootId && url !== undefined && !/^(?:$|about:(?:blank|srcdoc))/i.test(url) && isSensitiveOopifOrigin(url, fence);
  const fenced = new Set((read.frames ?? []).filter(isFenced).map((frame) => frame.frameId));
  if (fenced.size === 0) return read;
  const isWithheld = (frameId: string): boolean => {
    let at: string | null | undefined = frameId;
    for (let hops = 0; at && at !== rootId && hops <= parents.size; hops += 1) {
      if (fenced.has(at)) return true;
      at = parents.get(at);
    }
    return false;
  };
  return {
    ...read,
    frames: (read.frames ?? []).map((frame) => (isWithheld(frame.frameId) ? { frameId: frame.frameId, parentFrameId: frame.parentFrameId, omitted: "cross_origin" } : frame)),
    elements: read.elements.filter((el) => !isWithheld(el.frameId)),
  };
}

/** Stitches safe cross-origin OOPIFs into the draft, translating frame-local document bounds into root-document coordinates. */
export async function collectSafeOopifObservations(input: {
  readonly baseDraft: ObservationDraft;
  readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  readonly attachedTargets: ReadonlyArray<OopifTargetDescriptor>;
  readonly readFrame: (
    target: OopifTargetDescriptor & { readonly origin: string; readonly frameAlias: string },
  ) => Promise<FrameRead["elements"] | FrameRead>;
  readonly fencedOrigins?: ReadonlySet<string>;
  readonly isFencedOrigin?: (origin: string) => boolean;
  readonly keepAutoAttach?: boolean;
  readonly rootScroll?: ScrollOffset;
  readonly viewport?: { readonly width: number; readonly height: number };
}): Promise<ObservationDraft> {
  await input.send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
  try {
    const framesById = new Map<string, ObservedFrame>();
    const frameOrder: string[] = [];
    for (const frame of input.baseDraft.frames) {
      framesById.set(frame.frameId, frame);
      frameOrder.push(frame.frameId);
    }
    const elements: Array<ObservedElement & { readonly sensitive?: boolean }> = [...input.baseDraft.elements];
    let observedCount = 0;
    const fence = {
      ...(input.fencedOrigins ? { fencedOrigins: input.fencedOrigins } : {}),
      ...(input.isFencedOrigin ? { isFencedOrigin: input.isFencedOrigin } : {}),
    };

    for (const target of input.attachedTargets) {
      if (target.type !== "iframe") continue;
      if (!FRAME_ID.test(target.frameId)) continue;
      const origin = safeFrameOrigin(target.url);
      const box = validRect(target.bounds);
      const bounds = box ? { ...box, x: box.x + (input.rootScroll?.x ?? 0), y: box.y + (input.rootScroll?.y ?? 0) } : undefined;
      const tooSmall = bounds !== undefined && (bounds.width < OOPIF_MIN_EDGE || bounds.height < OOPIF_MIN_EDGE);
      const overCap = target.depth > OOPIF_MAX_DEPTH || observedCount >= OOPIF_MAX_IFRAMES;
      const excluded =
        !origin ||
        tooSmall ||
        overCap ||
        isSensitiveOopifOrigin(target.url, fence);

      const ensureOmittedFrame = () => {
        if (!framesById.has(target.frameId)) frameOrder.push(target.frameId);
        framesById.set(target.frameId, {
          frameId: target.frameId,
          parentFrameId: target.parentFrameId,
          ...(origin ? { origin } : {}),
          ...(target.name ? { name: target.name } : {}),
          ...(target.id ? { id: target.id } : {}),
          ...(bounds ? { bounds } : {}),
          omitted: "cross_origin",
        });
      };

      if (excluded) {
        ensureOmittedFrame();
        continue;
      }

      const frameIndex = observedCount + 1;
      const frameAlias = `f${frameIndex}`;
      try {
        const readResult = await input.readFrame({ ...target, origin, frameAlias });
        const { elements: childElements, frames: extraFrames, scroll } = withholdFencedSubframes("elements" in readResult ? readResult : { elements: readResult }, target.frameId, fence);
        observedCount += 1;
        if (!framesById.has(target.frameId)) frameOrder.push(target.frameId);
        framesById.set(target.frameId, {
          frameId: target.frameId, parentFrameId: target.parentFrameId, url: target.url, origin,
          ...(target.name ? { name: target.name } : {}), ...(target.id ? { id: target.id } : {}), ...(bounds ? { bounds } : {}), frameAlias,
        });
        const nestedSafeFrames = new Set<string>([target.frameId]);
        if (extraFrames) {
          for (const sub of extraFrames) {
            if (sub.frameId === target.frameId || !FRAME_ID.test(sub.frameId)) continue;
            if (!framesById.has(sub.frameId)) frameOrder.push(sub.frameId);
            framesById.set(sub.frameId, sub);
            if (sub.omitted === undefined) nestedSafeFrames.add(sub.frameId);
          }
        }
        const { x: scaleX, y: scaleY } = target.scale ?? { x: 1, y: 1 };
        const offsetX = (bounds?.x ?? 0) - (scroll?.x ?? 0) * scaleX;
        const offsetY = (bounds?.y ?? 0) - (scroll?.y ?? 0) * scaleY;
        const translate = (rect: Rect): Rect => ({ x: rect.x * scaleX + offsetX, y: rect.y * scaleY + offsetY, width: rect.width * scaleX, height: rect.height * scaleY });
        const inTab = input.viewport && bounds ? { ...input.viewport, scrollX: input.rootScroll?.x ?? 0, scrollY: input.rootScroll?.y ?? 0 } : undefined;
        for (const child of childElements) {
          const preservedFrameId = nestedSafeFrames.has(child.frameId) ? child.frameId : target.frameId;
          const box = child.bounds ? translate(child.bounds) : undefined;
          const leftView = isOutsideViewport(box, inTab) && !child.states?.includes("offscreen");
          elements.push({
            ...child, frameId: preservedFrameId,
            ...(box ? { bounds: box } : {}), ...(child.clip ? { clip: translate(child.clip) } : {}), ...(leftView ? { states: [...(child.states ?? []), "offscreen" as const] } : {}),
            ...(child.backendNodeId > 0 ? { stitchedRef: formatStitchedRef(frameIndex, child.backendNodeId) } : {}),
          });
        }
      } catch {
        ensureOmittedFrame();
      }
    }

    const frames = frameOrder.map((id) => framesById.get(id)).filter((frame): frame is ObservedFrame => frame !== undefined);
    return { ...input.baseDraft, frames, elements };
  } finally {
    if (!input.keepAutoAttach) {
      await input.send("Target.setAutoAttach", { autoAttach: false, waitForDebuggerOnStart: false, flatten: true }).catch(() => undefined);
    }
  }
}

/** An observation with only some of its elements, which counts anew how many of them are whole. */
export function keepElements<T extends { readonly elements: ReadonlyArray<object>; readonly wholeElements?: number }>(observation: T, elements: T["elements"]): T {
  const whole = new Set(observation.elements.slice(0, observation.wholeElements ?? 0));
  return { ...observation, elements, ...(observation.wholeElements !== undefined ? { wholeElements: elements.filter((el) => whole.has(el)).length } : {}) };
}

export function scopeObservation(
  observation: Observation,
  options: { readonly rootBackendNodeId?: number; readonly frameId?: string },
): Observation {
  let kept = observation.elements;
  if (options.frameId !== undefined) kept = kept.filter((el) => el.frameId === options.frameId);
  if (options.rootBackendNodeId !== undefined) {
    const root = options.rootBackendNodeId;
    kept = elementSubtree(kept, root, options.frameId ?? frameOfNode(kept, root));
  }
  const usedFrames = new Set(kept.map((el) => el.frameId));
  const frames = observation.frames.filter((frame) => frame.parentFrameId === null || usedFrames.has(frame.frameId));
  return { ...keepElements(observation, kept), frames };
}

function formatElementLine(el: ObservedElement): string {
  const ref = el.stitchedRef ?? `#${el.backendNodeId}`;
  const parts: string[] = [`[${ref}]`, el.role];
  if (el.name) parts.push(JSON.stringify(el.name));
  if (el.text) parts.push(JSON.stringify(el.text));
  if (el.href) parts.push(`href=${JSON.stringify(el.href)}`);
  if (el.field) parts.push(`field(${el.field.kind}${el.field.filled ? ",filled" : ""}${el.field.checked ? ",checked" : ""})`);
  if (el.states && el.states.length > 0) parts.push(`states(${el.states.join(",")})`);
  if (el.omitted) parts.push(`omitted(${el.omitted})`);
  return parts.join(" ");
}

export interface ObservationDiff {
  readonly full: boolean;
  readonly baseSurfaceGeneration: number | null;
  readonly surfaceGeneration: number;
  readonly urlChanged: boolean;
  readonly titleChanged: boolean;
  readonly addedElements: ReadonlyArray<ObservedElement>;
  readonly changedElements: ReadonlyArray<ObservedElement>;
  readonly removedBackendNodeIds: ReadonlyArray<number>;
  readonly unchangedCount: number;
  readonly lines: ReadonlyArray<string>;
}

export function diffObservations(previous: Observation | null, current: Observation): ObservationDiff {
  if (previous === null) {
    return {
      full: true,
      baseSurfaceGeneration: null,
      surfaceGeneration: current.surfaceGeneration,
      urlChanged: true,
      titleChanged: true,
      addedElements: current.elements,
      changedElements: [],
      removedBackendNodeIds: [],
      unchangedCount: 0,
      lines: current.elements.map((el) => `+ ${formatElementLine(el)}`),
    };
  }
  const prevByKey = new Map<string, { readonly el: ObservedElement; readonly line: string }>();
  const keyOf = (el: ObservedElement) => `${el.frameId}:${el.backendNodeId}`;
  for (const el of previous.elements) {
    prevByKey.set(keyOf(el), { el, line: formatElementLine(el) });
  }
  const seenKeys = new Set<string>();
  const addedElements: ObservedElement[] = [];
  const changedElements: ObservedElement[] = [];
  const lines: string[] = [];
  let unchangedCount = 0;

  for (const el of current.elements) {
    const key = keyOf(el);
    seenKeys.add(key);
    const line = formatElementLine(el);
    const prev = prevByKey.get(key);
    if (!prev) {
      addedElements.push(el);
      lines.push(`+ ${line}`);
    } else if (prev.line !== line) {
      changedElements.push(el);
      lines.push(`- ${prev.line}`);
      lines.push(`+ ${line}`);
    } else {
      unchangedCount += 1;
    }
  }
  const removedBackendNodeIds: number[] = [];
  for (const [key, prev] of prevByKey) {
    if (!seenKeys.has(key)) {
      removedBackendNodeIds.push(prev.el.backendNodeId);
      lines.push(`- ${prev.line}`);
    }
  }
  return {
    full: false,
    baseSurfaceGeneration: previous.surfaceGeneration,
    surfaceGeneration: current.surfaceGeneration,
    urlChanged: previous.url !== current.url,
    titleChanged: previous.title !== current.title,
    addedElements,
    changedElements,
    removedBackendNodeIds,
    unchangedCount,
    lines,
  };
}
