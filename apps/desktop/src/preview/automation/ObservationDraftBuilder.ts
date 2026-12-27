// observe() slice I3, part 1 (lane P3-B): the pure step from Chromium's own snapshots to an ObservationDraft. The
// implementation calls DOMSnapshot.captureSnapshot, Accessibility.getFullAXTree and Page.getFrameTree on the tab's
// debugger (internal calls, never on the agent lease; no page script runs, so a page cannot shape the walk) and hands
// the results here. What this decides:
// - Order: document order, with a same-origin iframe's document walked where its <iframe> stands.
// - Frames: a document whose origin differs from the top document, and a frame of the frame tree with no document in
//   the snapshot (an out-of-process frame), are marked cross_origin; nothing inside them is read.
// - Elements: those with a meaningful AX role, links, buttons and form fields; text runs are the rendered text of text
//   nodes (layout text). Hidden nodes (no layout) are skipped. Text inside form fields (textarea text, contenteditable
//   text) is never a text run: fields carry kind and filled only (owner condition: no typed value).
// - Sensitive: P3-V isSensitiveField on type / autocomplete / name / id, or CSS -webkit-text-security other than none.
//   Their values go to sensitiveValues (the delivery session remembers them for masking) and never into the draft.
// - Closed shadow roots: Chromium's snapshot follows the flat tree and marks every node inside a shadow tree with its
//   root's type (no fragment nodes). Content of a closed root is one closed_shadow omission per host; nothing inside
//   is read.
// - Names (review FAIL on 1058fc1): an AX name computed from contents can carry typed text or closed-shadow text. An
//   element whose subtree holds a field or closed-shadow content (and a field whose role takes its name from its
//   contents) is named only from aria-label / title / alt; and any name containing a value typed in this snapshot is
//   dropped. A run of password mask glyphs in a name becomes a fixed eight bullets (maskPasswordGlyphRuns).
// - Hidden: elements without layout or with visibility hidden are not emitted (their children are still walked, so
//   display: contents works); input type=hidden is skipped.
// - Budget: at most maxDraftElements elements are emitted; the rest is counted as cap.
import { maskPasswordBullets } from "@goat2/browser-core";
import type { FieldAttributes } from "@goat2/secret-redaction";
import { isSensitiveOopifOrigin, type FieldState, type ObservationDraft, type ObservedElement, type ObservedFrame, type Rect, type ScrollOffset } from "./Observation.ts";
import { isOutsideViewport, collectElementStates, computeOccludedNodes } from "./ObservationElementMeta.ts";
import { finiteOr0 } from "./snapshotGeometry.ts";

/** The parts of DOMSnapshot.captureSnapshot this step reads (Chromium protocol shapes; boxes in CSS pixels, snapshotGeometry.ts). */
export interface DomSnapshot {
  readonly documents: ReadonlyArray<{
    readonly documentURL: number;
    readonly frameId: number;
    readonly scrollOffsetX?: number;
    readonly scrollOffsetY?: number;
    readonly nodes: {
      readonly parentIndex?: ReadonlyArray<number>;
      readonly nodeType?: ReadonlyArray<number>;
      readonly nodeName?: ReadonlyArray<number>;
      readonly nodeValue?: ReadonlyArray<number>;
      readonly backendNodeId?: ReadonlyArray<number>;
      readonly attributes?: ReadonlyArray<ReadonlyArray<number>>;
      readonly inputValue?: { readonly index: ReadonlyArray<number>; readonly value: ReadonlyArray<number> };
      /** TEXTAREA values (review P1-3 on 1058fc1: not inputValue). */
      readonly textValue?: { readonly index: ReadonlyArray<number>; readonly value: ReadonlyArray<number> };
      readonly inputChecked?: { readonly index: ReadonlyArray<number> };
      readonly optionSelected?: { readonly index: ReadonlyArray<number> };
      readonly contentDocumentIndex?: { readonly index: ReadonlyArray<number>; readonly value: ReadonlyArray<number> };
      /** Per node inside a shadow tree: its containing root's type ("open" / "closed" / "user-agent"). */
      readonly shadowRootType?: { readonly index: ReadonlyArray<number>; readonly value: ReadonlyArray<number> };
    };
    readonly layout: {
      readonly nodeIndex: ReadonlyArray<number>;
      readonly styles: ReadonlyArray<ReadonlyArray<number>>;
      readonly bounds: ReadonlyArray<ReadonlyArray<number>>;
      readonly text: ReadonlyArray<number>;
      readonly paintOrders?: ReadonlyArray<number>;
    };
  }>;
  readonly strings: ReadonlyArray<string>;
}

/** computedStyles passed to captureSnapshot, in this order (first 3 indices preserved for snapshot mocks). */
export const SNAPSHOT_STYLES = [
  "visibility",
  "-webkit-text-security",
  "-webkit-user-modify",
  "cursor",
  "pointer-events",
  "opacity",
  "position",
  "background-color",
  "border-left-width",
  "border-top-width",
  "padding-left",
  "padding-top",
] as const;

/** Elements the builder emits at most (finalize keeps far fewer); the rest is counted as cap. */
export const MAX_DRAFT_ELEMENTS = 16_384;

export interface AxNode {
  readonly frameId?: string;
  readonly backendDOMNodeId?: number;
  readonly ignored?: boolean;
  readonly role?: { readonly value?: unknown };
  readonly name?: { readonly value?: unknown };
  readonly properties?: ReadonlyArray<{ readonly name?: string; readonly value?: { readonly value?: unknown } }>;
}

export interface FrameTreeNode {
  readonly frame: { readonly id: string; readonly parentId?: string; readonly url: string; readonly mimeType?: string };
  readonly childFrames?: ReadonlyArray<FrameTreeNode>;
}

const NOT_INTERESTING_ROLES: ReadonlySet<string> = new Set(["generic", "none", "presentation", "StaticText", "InlineTextBox", "LineBreak", "RootWebArea", "WebArea", "Iframe", "iframe"]);
/** Field roles whose AX name comes from a label, never from the field's own contents. */
const LABEL_NAMED_ROLES: ReadonlySet<string> = new Set(["textbox", "searchbox", "combobox", "listbox", "checkbox", "radio", "slider", "spinbutton", "switch"]);
const SKIPPED_TAGS: ReadonlySet<string> = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "TITLE", "META", "LINK"]);
const BUTTON_INPUTS: ReadonlySet<string> = new Set(["submit", "button", "reset", "image"]);
const NOT_TYPED_INPUTS: ReadonlySet<string> = new Set(["checkbox", "radio", "submit", "button", "reset", "image", "hidden", "file", "color", "range"]);
/** Field kinds whose placeholder is a visible prompt while they are empty (observe() shows it beside the name). */
const PLACEHOLDER_KINDS: ReadonlySet<FieldState["kind"]> = new Set(["text", "email", "number", "tel", "url", "search", "textarea"]);
const INPUT_KINDS: Readonly<Record<string, FieldState["kind"]>> = {
  text: "text", password: "password", email: "email", number: "number", tel: "tel", url: "url", search: "search",
  date: "date", "datetime-local": "date", month: "date", week: "date", time: "date", checkbox: "checkbox",
  radio: "radio", range: "range", file: "file",
};
const MIN_TYPED_MATCH = 3;
/** HTML default / boolean / low-entropy tokens that must never pollute global sensitiveValues masking (BD-216). */
const LOW_ENTROPY_DEFAULT_VALUES: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);
const isMaskableSensitiveValue = (raw: string): boolean => {
  const trimmed = raw.trim();
  if (trimmed === "") return false;
  if (LOW_ENTROPY_DEFAULT_VALUES.has(trimmed.toLowerCase())) return false;
  const compact = trimmed.replace(/\s+/g, "");
  if (compact.length < MIN_TYPED_MATCH && !/^\d+$/.test(compact)) return false;
  return true;
};
/** Above this many typed values (or chars) no AX name is used at all: names come from attributes only (bounded work). */
const MAX_TYPED_VALUES = 512;
const MAX_TYPED_CHARS = 65_536;
const collapse = (text: string) => text.replace(/\s+/g, " ").trim();
const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
/**
 * Chromium puts one mask glyph per character of a hidden password value into accessible names (a field labelled by
 * itself, a group or button labelled or described by the field): U+2022 on macOS and Linux, U+25CF on Windows, and
 * the -webkit-text-security shapes. Every run of two or more becomes the fixed eight bullets (browser-core
 * PASSWORD_VALUE_MASK, one pass over the name), so a name never tells the length.
 */
export const maskPasswordGlyphRuns = (name: string): string => maskPasswordBullets(name);

const originOf = (url: string): string | null => {
  try {
    const parsed = new URL(url);
    return parsed.origin === "null" ? null : parsed.origin;
  } catch {
    return null;
  }
};

/** Blank / srcdoc child documents inherit their parent frame's origin in Chromium (BD-201). */
const isInheritedOriginUrl = (url: string): boolean => {
  const trimmed = url.trim().toLowerCase();
  return (
    trimmed === "" ||
    trimmed === "about:blank" ||
    trimmed.startsWith("about:blank?") ||
    trimmed.startsWith("about:blank#") ||
    trimmed === "about:srcdoc" ||
    trimmed.startsWith("about:srcdoc?") ||
    trimmed.startsWith("about:srcdoc#")
  );
};

const isPdfMimeType = (raw: string | undefined): boolean =>
  typeof raw === "string" && /^application\/(?:(?:x-)?pdf|x-google-chrome-pdf)(?:\s*;|$)/i.test(raw.trim());

/** Elements Chromium's PDF viewer is hosted in; it puts them in a closed shadow root of the document it creates. */
const PDF_HOST_TAGS: ReadonlySet<string> = new Set(["EMBED", "OBJECT", "IFRAME"]);

const px = (value: string): number => finiteOr0(Number.parseFloat(value));

/** The part of the root document that is in sight, in its own pixels. */
type VisibleArea = { readonly width: number; readonly height: number; readonly scrollX: number; readonly scrollY: number };
/** No box is in it. */
const NOTHING_VISIBLE: VisibleArea = { width: 1, height: 1, scrollX: Infinity, scrollY: Infinity };
/** What is in sight of an iframe's document: the part of the iframe's box that is. */
const visibleWithin = (area: VisibleArea | undefined, box: Rect | undefined): VisibleArea | undefined => {
  if (!area || !box) return area;
  const scrollX = Math.max(area.scrollX, box.x), scrollY = Math.max(area.scrollY, box.y);
  const width = Math.min(area.scrollX + area.width, box.x + box.width) - scrollX;
  const height = Math.min(area.scrollY + area.height, box.y + box.height) - scrollY;
  return width > 0 && height > 0 ? { width, height, scrollX, scrollY } : NOTHING_VISIBLE;
};
/** A longer name is cut before it reaches the agent (Observation.ts maxNameChars), so its text is kept. */
const MAX_NAME_STANDING_FOR_TEXT = 1024;

const CHROMIUM_PDF_VIEWER_EXTENSION_PREFIX = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/";

const hasChromiumPdfViewerChildFrame = (node: FrameTreeNode): boolean =>
  (node.childFrames ?? []).some(
    (child) =>
      child.frame.url.toLowerCase().startsWith(CHROMIUM_PDF_VIEWER_EXTENSION_PREFIX) ||
      isPdfMimeType(child.frame.mimeType) ||
      hasChromiumPdfViewerChildFrame(child),
  );

const rare = (data: { readonly index: ReadonlyArray<number>; readonly value: ReadonlyArray<number> } | undefined) => {
  const map = new Map<number, number>();
  if (data) data.index.forEach((node, at) => map.set(node, data.value[at] as number));
  return map;
};

export function buildObservationDraft(input: {
  readonly ref: ObservationDraft["ref"];
  readonly surfaceGeneration: number;
  readonly title: string;
  readonly snapshot: DomSnapshot;
  readonly ax: ReadonlyArray<AxNode>;
  readonly frameTree: FrameTreeNode;
  readonly isSensitiveField: (field: FieldAttributes) => boolean;
  readonly maxDraftElements?: number;
  readonly fencedOrigins?: ReadonlySet<string>;
  readonly isFencedOrigin?: (origin: string) => boolean;
  readonly contentType?: "application/pdf";
  readonly viewport?: { readonly width: number; readonly height: number };
}): { readonly draft: ObservationDraft; readonly sensitiveValues: ReadonlyArray<string> } {
  const { snapshot } = input;
  const budget = input.maxDraftElements ?? MAX_DRAFT_ELEMENTS;
  const str = (index: number | undefined): string => (index === undefined || index < 0 ? "" : (snapshot.strings[index] ?? ""));
  const axByFrameAndBackend = new Map<string, AxNode>();
  const axByBackend = new Map<number, AxNode>();
  for (const node of input.ax) {
    if (typeof node.backendDOMNodeId === "number" && !node.ignored) {
      if (typeof node.frameId === "string" && node.frameId.length > 0) {
        axByFrameAndBackend.set(`${node.frameId}\u0000${node.backendDOMNodeId}`, node);
      } else {
        axByBackend.set(node.backendDOMNodeId, node);
      }
    }
  }

  const top = snapshot.documents[0];
  const topFrameId = top ? str(top.frameId) : "";
  const topOrigin = top ? originOf(str(top.documentURL)) : null;
  let detectedPdf =
    input.contentType === "application/pdf" ||
    isPdfMimeType(input.frameTree.frame.mimeType) ||
    hasChromiumPdfViewerChildFrame(input.frameTree);
  const frames: ObservedFrame[] = [];
  const elements: Array<ObservedElement & { sensitive?: boolean }> = [];
  const sensitiveValues: string[] = [];
  let omittedCap = 0;
  const seenFrames = new Set<string>();
  const frameParent = new Map<string, string | null>();
  const frameTreeUrl = new Map<string, string>();
  const docUrlByFrameId = new Map<string, string>();
  for (const doc of snapshot.documents) {
    const fid = str(doc.frameId);
    if (fid) docUrlByFrameId.set(fid, str(doc.documentURL));
  }
  const visitTree = (node: FrameTreeNode, parent: string | null) => {
    frameParent.set(node.frame.id, parent);
    frameTreeUrl.set(node.frame.id, typeof node.frame.url === "string" ? node.frame.url : "");
    for (const child of node.childFrames ?? []) visitTree(child, node.frame.id);
  };
  visitTree(input.frameTree, null);
  const sensitiveOpts = {
    ...(input.fencedOrigins ? { fencedOrigins: input.fencedOrigins } : {}),
    ...(input.isFencedOrigin ? { isFencedOrigin: input.isFencedOrigin } : {}),
  };
  const resolvedFrameCache = new Map<string, { readonly origin: string | null; readonly blocked: boolean }>();
  const resolveFrameSecurity = (
    fid: string,
    visiting: Set<string>,
  ): { readonly origin: string | null; readonly blocked: boolean } => {
    const cached = resolvedFrameCache.get(fid);
    if (cached) return cached;
    if (fid === topFrameId) {
      const rootRes = { origin: topOrigin, blocked: topOrigin === null };
      resolvedFrameCache.set(fid, rootRes);
      return rootRes;
    }
    if (!frameParent.has(fid) || visiting.has(fid)) {
      return { origin: null, blocked: true };
    }
    const parentId = frameParent.get(fid) ?? null;
    if (parentId === null) {
      return { origin: null, blocked: true };
    }
    visiting.add(fid);
    const parentState = resolveFrameSecurity(parentId, visiting);
    visiting.delete(fid);
    if (parentState.blocked || parentState.origin === null) {
      const blockedRes = { origin: null, blocked: true };
      resolvedFrameCache.set(fid, blockedRes);
      return blockedRes;
    }
    const snapUrl = docUrlByFrameId.get(fid);
    const treeUrl = frameTreeUrl.get(fid);
    const snapInherited = snapUrl === undefined || isInheritedOriginUrl(snapUrl);
    const treeInherited = treeUrl === undefined || isInheritedOriginUrl(treeUrl);
    const primaryUrl = !snapInherited ? snapUrl : !treeInherited ? treeUrl : (snapUrl ?? treeUrl ?? "");
    const inherited = isInheritedOriginUrl(primaryUrl);
    const effectiveOrigin = inherited ? parentState.origin : originOf(primaryUrl);
    if (effectiveOrigin === null) {
      const blockedRes = { origin: null, blocked: true };
      resolvedFrameCache.set(fid, blockedRes);
      return blockedRes;
    }
    // Fail closed if either the resolved origin or any concrete frame/document URL is sensitive or opaque.
    const crossOrigin = effectiveOrigin !== topOrigin;
    const secondaryOpaqueOrSensitive =
      (!snapInherited && (originOf(snapUrl) === null || (originOf(snapUrl) !== topOrigin && isSensitiveOopifOrigin(snapUrl, sensitiveOpts)))) ||
      (!treeInherited && (originOf(treeUrl) === null || (originOf(treeUrl) !== topOrigin && isSensitiveOopifOrigin(treeUrl, sensitiveOpts))));
    const blocked =
      secondaryOpaqueOrSensitive ||
      (crossOrigin &&
        (isSensitiveOopifOrigin(effectiveOrigin, sensitiveOpts) ||
          (!inherited && isSensitiveOopifOrigin(primaryUrl, sensitiveOpts))));
    const res = { origin: effectiveOrigin, blocked };
    resolvedFrameCache.set(fid, res);
    return res;
  };
  const push = (element: ObservedElement & { sensitive?: boolean }) => {
    if (elements.length >= budget) omittedCap += 1;
    else elements.push(element);
  };

  /** shift: from this document's own coordinates (the snapshot's) to the root document's. docViewport: what is in sight of it. */
  const walkDocument = (documentIndex: number, shift: ScrollOffset, docViewport: VisibleArea | undefined): void => {
    const doc = snapshot.documents[documentIndex];
    if (!doc) return;
    const frameId = str(doc.frameId);
    if (seenFrames.has(frameId)) return;
    seenFrames.add(frameId);
    const url = str(doc.documentURL);
    const parentFrameId = frameParent.get(frameId) ?? null;
    const inheritedOrigin = documentIndex !== 0 && isInheritedOriginUrl(url);
    let effectiveOrigin = topOrigin;
    if (documentIndex !== 0) {
      const resolved = resolveFrameSecurity(frameId, new Set());
      if (topOrigin === null || resolved.blocked || resolved.origin === null) {
        frames.push({
          frameId,
          parentFrameId,
          ...(resolved.origin !== null ? { origin: resolved.origin } : {}),
          omitted: "cross_origin",
        });
        return;
      }
      effectiveOrigin = resolved.origin;
    }
    frames.push({
      frameId,
      parentFrameId,
      url: inheritedOrigin ? (url || "about:blank") : url,
      ...(documentIndex !== 0 && effectiveOrigin !== null && effectiveOrigin !== topOrigin ? { origin: effectiveOrigin } : {}),
    });
    const nodes = doc.nodes;
    const count = nodes.nodeType?.length ?? 0;
    const parentOf = (node: number) => nodes.parentIndex?.[node] ?? -1;
    const layoutOf = new Map<number, number>();
    doc.layout.nodeIndex.forEach((node, at) => layoutOf.set(node, at));
    const inputValues = rare(nodes.inputValue);
    const textValues = rare(nodes.textValue);
    const contentDocs = rare(nodes.contentDocumentIndex);
    const shadowTypes = rare(nodes.shadowRootType);
    const checked = new Set(nodes.inputChecked?.index ?? []);
    const selectedOptions = new Set(nodes.optionSelected?.index ?? []);
    const tagOf = (node: number) => str(nodes.nodeName?.[node]).toUpperCase();
    const attrsOf = (node: number): Record<string, string> => {
      const list = nodes.attributes?.[node] ?? [];
      const out: Record<string, string> = {};
      for (let at = 0; at + 1 < list.length; at += 2) out[str(list[at]).toLowerCase()] = str(list[at + 1]);
      return out;
    };
    const boundsOf = (node: number): Rect | undefined => {
      const at = layoutOf.get(node);
      const box = at === undefined ? undefined : doc.layout.bounds[at];
      return box && box.length >= 4
        ? { x: (box[0] as number) + shift.x, y: (box[1] as number) + shift.y, width: box[2] as number, height: box[3] as number }
        : undefined;
    };
    const styleOf = (node: number, name: (typeof SNAPSHOT_STYLES)[number]): string => {
      const at = layoutOf.get(node);
      const styles = at === undefined ? undefined : doc.layout.styles[at];
      return styles ? str(styles[SNAPSHOT_STYLES.indexOf(name)]) : "";
    };
    const styleByIndex = (node: number, idx: number): string => {
      const at = layoutOf.get(node);
      const styles = at === undefined ? undefined : doc.layout.styles[at];
      return styles ? str(styles[idx]) : "";
    };
    /** The document of an iframe starts at the iframe's content box, less what is scrolled out of it. */
    const childShift = (iframe: number, childIndex: number): ScrollOffset => {
      const box = boundsOf(iframe) ?? { x: shift.x, y: shift.y };
      const child = snapshot.documents[childIndex];
      return {
        x: box.x + px(styleOf(iframe, "border-left-width")) + px(styleOf(iframe, "padding-left")) - finiteOr0(child?.scrollOffsetX),
        y: box.y + px(styleOf(iframe, "border-top-width")) + px(styleOf(iframe, "padding-top")) - finiteOr0(child?.scrollOffsetY),
      };
    };
    const layoutText = (node: number): string => {
      const at = layoutOf.get(node);
      return at === undefined ? "" : str(doc.layout.text[at]);
    };

    // Closed shadow DOM is pierced via Raw CDP on non-sensitive origins (with full field-sensitivity & masking);
    // sensitive/fenced/opaque origins stay strictly fenced as `omitted: "closed_shadow"`.
    const fenceClosedShadow =
      effectiveOrigin === null ||
      isSensitiveOopifOrigin(effectiveOrigin, sensitiveOpts) ||
      (!inheritedOrigin && isSensitiveOopifOrigin(url, sensitiveOpts));

    // Pass 1 (document order): skipped subtrees, fenced closed shadow content, fields, each node's field, field text.
    const skip = new Uint8Array(count);
    const closed = new Uint8Array(count);
    const isField = new Uint8Array(count);
    const fieldOf = new Int32Array(count).fill(-1);
    const fieldText = new Map<number, string>();
    const fieldPieces = new Map<number, string[]>();
    const attrsCache = new Map<number, Record<string, string>>();
    const attrs = (node: number) => {
      let cached = attrsCache.get(node);
      if (!cached) attrsCache.set(node, (cached = attrsOf(node)));
      return cached;
    };
    const occludedNodes = computeOccludedNodes({
      doc,
      str,
      styleOf: styleByIndex,
      tagOf,
      attrsOf: attrs,
      styleIndices: {
        visibility: 0,
        pointerEvents: 4,
        opacity: 5,
        position: 6,
        backgroundColor: 7,
      },
    });
    for (let node = 0; node < count; node++) {
      // Before anything is skipped: the viewer's element says the tab shows a PDF, and nothing else of it is read.
      if (documentIndex === 0 && nodes.nodeType?.[node] === 1 && PDF_HOST_TAGS.has(tagOf(node)) && isPdfMimeType(attrs(node)["type"])) detectedPdf = true;
      const parent = parentOf(node);
      if (parent >= 0) {
        if (skip[parent]) skip[node] = 1;
        fieldOf[node] = fieldOf[parent] as number;
      }
      if (fenceClosedShadow && shadowTypes.has(node) && str(shadowTypes.get(node)) === "closed") {
        closed[node] = 1;
        skip[node] = 1;
      }
      if (skip[node]) continue;
      const type = nodes.nodeType?.[node];
      if (type === 3) {
        if (fieldOf[node] !== -1) {
          const owner = fieldOf[node] as number;
          const piece = layoutText(node);
          fieldText.set(owner, (fieldText.get(owner) ?? "") + piece);
          const pieces = fieldPieces.get(owner);
          if (pieces) pieces.push(piece);
          else fieldPieces.set(owner, [piece]);
        }
        continue;
      }
      if (type !== 1) continue;
      const tag = tagOf(node);
      if (SKIPPED_TAGS.has(tag)) {
        skip[node] = 1;
        continue;
      }
      const a = attrs(node);
      const inputType = (a["type"] ?? "text").toLowerCase();
      if (tag === "INPUT" && inputType === "hidden") {
        // Never emitted, but a secret it holds still masks page echoes (review P1-2 on 3980533).
        const value = str(inputValues.get(node));
        if (
          isMaskableSensitiveValue(value) &&
          input.isSensitiveField({
            type: a["type"] ?? null,
            autocomplete: a["autocomplete"] ?? null,
            name: a["name"] ?? null,
            id: a["id"] ?? null,
            ariaLabel: a["aria-label"] ?? null,
            placeholder: a["placeholder"] ?? null,
            title: a["title"] ?? null,
          })
        )
          sensitiveValues.push(value);
        skip[node] = 1;
        continue;
      }
      const editable = (a["contenteditable"] !== undefined && a["contenteditable"] !== "false") || styleOf(node, "-webkit-user-modify").startsWith("read-write");
      const field = tag === "TEXTAREA" || tag === "SELECT" || (tag === "INPUT" && !BUTTON_INPUTS.has(inputType)) || editable;
      if (field && fieldOf[node] === -1) {
        isField[node] = 1;
        fieldOf[node] = node;
      }
    }
    // Every field: its value, its selected labels, and whether it is sensitive, visible or not (review P1-2 on 3980533:
    // a hidden password still masks page echoes). Typed values (per text node and per line) feed the name check.
    const valueOf = new Map<number, string>();
    const selectedOf = new Map<number, string[]>();
    const sensitiveField = new Uint8Array(count);
    const typedSet = new Set<string>();
    let typedChars = 0;
    const addTyped = (text: string) => {
      const value = collapse(text);
      if (value.length < MIN_TYPED_MATCH || typedSet.has(value)) return;
      typedSet.add(value);
      typedChars += value.length;
    };
    for (let node = 0; node < count; node++) {
      if (!isField[node]) continue;
      const tag = tagOf(node);
      const a = attrs(node);
      const inputType = (a["type"] ?? "text").toLowerCase();
      const editable = tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT";
      const value = tag === "TEXTAREA" ? str(textValues.get(node)) : editable ? (fieldText.get(node) ?? "") : tag === "SELECT" ? "" : str(inputValues.get(node));
      valueOf.set(node, value);
      const selected: string[] = [];
      if (tag === "SELECT")
        for (let child = node + 1; child < count; child++) {
          let ancestor = parentOf(child);
          while (ancestor > node) ancestor = parentOf(ancestor);
          if (ancestor !== node) break;
          if (selectedOptions.has(child)) {
            const parts: string[] = [];
            // A closed dropdown lays out none of its options: their text is only in the DOM.
            for (let grand = child + 1; grand < count && parentOf(grand) === child; grand++) parts.push(layoutText(grand) || (nodes.nodeType?.[grand] === 3 ? str(nodes.nodeValue?.[grand]) : ""));
            selected.push(parts.join("").trim());
          }
        }
      selectedOf.set(node, selected);
      if (tag === "INPUT" && NOT_TYPED_INPUTS.has(inputType)) continue;
      const textSecurity = styleOf(node, "-webkit-text-security");
      const fieldBackendId = nodes.backendNodeId?.[node] ?? -1;
      const fieldAx = axByFrameAndBackend.get(`${frameId}\u0000${fieldBackendId}`) ?? axByBackend.get(fieldBackendId);
      const fieldAxName = typeof fieldAx?.name?.value === "string" ? fieldAx.name.value : null;
      const sensitive =
        input.isSensitiveField({
          type: a["type"] ?? null,
          autocomplete: a["autocomplete"] ?? null,
          name: a["name"] ?? null,
          id: a["id"] ?? null,
          ariaLabel: a["aria-label"] ?? null,
          placeholder: a["placeholder"] ?? null,
          title: a["title"] ?? null,
          label: fieldAxName,
        }) ||
        (textSecurity !== "" && textSecurity !== "none");
      if (sensitive) {
        sensitiveField[node] = 1;
        if (isMaskableSensitiveValue(value)) sensitiveValues.push(value);
        for (const label of selected) if (isMaskableSensitiveValue(label)) sensitiveValues.push(label);
      }
      addTyped(value);
      for (const line of value.split(/\r?\n/)) addTyped(line);
      for (const piece of fieldPieces.get(node) ?? []) addTyped(piece);
    }
    // One matcher over all typed values (whitespace-normalised, as AX names are); too many -> no AX names at all.
    const typedTooMany = typedSet.size > MAX_TYPED_VALUES || typedChars > MAX_TYPED_CHARS;
    const typedMatcher = !typedTooMany && typedSet.size > 0 ? new RegExp([...typedSet].map(escapeRegExp).join("|")) : null;
    // Pass 2 (bottom-up): elements whose subtree holds a field or closed shadow content.
    const unsafe = new Uint8Array(count);
    for (let node = count - 1; node >= 0; node--) {
      if (isField[node] || closed[node]) unsafe[node] = 1;
      const parent = parentOf(node);
      if (parent >= 0 && unsafe[node]) unsafe[parent] = 1;
    }
    const safeName = (node: number, role: string, axName: string): string => {
      const a = attrs(node);
      const fromAttrs = a["aria-label"] ?? a["title"] ?? a["alt"] ?? "";
      const useAx = !typedTooMany && !(unsafe[node] && !(isField[node] && LABEL_NAMED_ROLES.has(role)));
      const name = useAx ? axName : fromAttrs;
      return typedMatcher && typedMatcher.test(collapse(name)) ? "" : maskPasswordGlyphRuns(name);
    };

    // Pass 3 (document order): emit.
    const reportedClosedHosts = new Set<number>();
    const emittedNames = new Map<number, string>();
    /** Whether the closest emitted element around the text says just the same as its name. */
    const namedByParent = (node: number, text: string): boolean => {
      let ancestor = parentOf(node);
      while (ancestor >= 0 && !emittedNames.has(ancestor)) ancestor = parentOf(ancestor);
      const name = emittedNames.get(ancestor) ?? "";
      return name !== "" && name.length <= MAX_NAME_STANDING_FOR_TEXT && collapse(name) === collapse(text);
    };
    for (let node = 0; node < count; node++) {
      if (closed[node]) {
        // One omission per closed host (the first node of its tree that is not inside a closed tree already).
        const parent = parentOf(node);
        if (parent >= 0 && !closed[parent] && !reportedClosedHosts.has(parent)) {
          reportedClosedHosts.add(parent);
          // Its own id (the first closed node), the host as parent: the host keeps its id (review P3 on 3980533).
          push({ frameId, backendNodeId: nodes.backendNodeId?.[node] ?? -1, parentBackendNodeId: nodes.backendNodeId?.[parent] ?? null, role: "generic", omitted: "closed_shadow" });
        }
        continue;
      }
      if (skip[node]) continue;
      const parent = parentOf(node);
      const type = nodes.nodeType?.[node];
      const contentDocEarly = contentDocs.get(node);
      // Past the budget nothing more is computed: emitted-kind nodes are only counted (review P1-1 on 3980533).
      if (elements.length >= budget) {
        if (type === 3 || type === 1) omittedCap += 1;
        if (contentDocEarly !== undefined) walkDocument(contentDocEarly, childShift(node, contentDocEarly), visibleWithin(docViewport, boundsOf(node)));
        continue;
      }
      const backendNodeId = nodes.backendNodeId?.[node] ?? -1;
      const parentBackendNodeId = parent >= 0 ? (nodes.backendNodeId?.[parent] ?? null) : null;
      if (type === 3) {
        // Text of a field (textarea text, editable content, option labels) is never a text run.
        if (fieldOf[node] !== -1) continue;
        const text = layoutText(node);
        if (!layoutOf.has(node) || text.trim() === "" || styleOf(parent, "visibility") === "hidden" || namedByParent(node, text)) continue;
        const bounds = boundsOf(node);
        push({ frameId, backendNodeId, parentBackendNodeId, role: "text", text, ...(isOutsideViewport(bounds, docViewport) ? { states: ["offscreen"] } : {}), ...(bounds ? { bounds } : {}) });
        continue;
      }
      if (type !== 1) continue;
      const contentDoc = contentDocs.get(node);
      const visible = layoutOf.has(node) && styleOf(node, "visibility") !== "hidden";
      const tag = tagOf(node);
      const a = attrs(node);
      const inputType = (a["type"] ?? "text").toLowerCase();
      const ax = axByFrameAndBackend.get(`${frameId}\u0000${backendNodeId}`) ?? axByBackend.get(backendNodeId);
      const role = typeof ax?.role?.value === "string" ? ax.role.value : "generic";
      const axName = typeof ax?.name?.value === "string" ? ax.name.value : "";
      if (visible && isField[node]) {
        const editable = tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT";
        const kind: FieldState["kind"] = editable ? "contenteditable" : tag === "TEXTAREA" ? "textarea" : tag === "SELECT" ? "select" : (INPUT_KINDS[inputType] ?? "other");
        const value = valueOf.get(node) ?? "";
        const sensitive = sensitiveField[node] === 1;
        const selected = selectedOf.get(node) ?? [];
        const filled = kind === "select" ? selected.length > 0 : kind === "checkbox" || kind === "radio" ? checked.has(node) : value !== "";
        const name =
          kind === "file"
            ? safeName(node, role, filled ? "" : axName) || a["placeholder"]?.trim() || "Choose File"
            : safeName(node, role, axName);
        // An empty text field's placeholder, when it adds to the name; never one that echoes a typed value.
        const hint = collapse(a["placeholder"] ?? "");
        const placeholder =
          !filled && !sensitive && !typedTooMany && PLACEHOLDER_KINDS.has(kind) && hint !== "" && hint !== collapse(name) && !(typedMatcher && typedMatcher.test(hint))
            ? maskPasswordGlyphRuns(hint)
            : "";
        const required = a["required"] !== undefined || a["aria-required"] === "true";
        const field: FieldState = {
          kind,
          filled,
          ...(required ? { required: true } : {}),
          ...(kind === "checkbox" || kind === "radio" ? { checked: checked.has(node) } : {}),
          ...(selected.length > 0 ? { selected } : {}),
          ...(placeholder ? { placeholder } : {}),
        };
        const bounds = boundsOf(node);
        const states = collectElementStates({
          tag,
          attrs: a,
          ax,
          nativeChecked: checked.has(node),
          nativeSelected: selectedOptions.has(node),
          cursor: styleOf(node, "cursor"),
          bounds,
          viewport: docViewport,
          occluded: occludedNodes.has(node),
        });
        push({
          frameId, backendNodeId, parentBackendNodeId, role, field,
          ...(name ? { name } : {}),
          ...(states.length ? { states } : {}),
          ...(bounds ? { bounds } : {}),
          ...(sensitive ? { sensitive: true } : {}),
        });
        emittedNames.set(node, name);
      } else if (visible && fieldOf[node] === -1) {
        const buttonInput = tag === "INPUT" && BUTTON_INPUTS.has(inputType);
        const isCanvas = tag === "CANVAS";
        const cursorPointer = styleOf(node, "cursor") === "pointer";
        const interesting = buttonInput || isCanvas || tag === "A" || tag === "BUTTON" || /^H[1-6]$/.test(tag) || cursorPointer || !NOT_INTERESTING_ROLES.has(role);
        if (interesting) {
          const level = /^H([1-6])$/.exec(tag);
          const name = safeName(node, role, axName);
          const bounds = boundsOf(node);
          const states = collectElementStates({
            tag,
            attrs: a,
            ax,
            nativeChecked: false,
            nativeSelected: selectedOptions.has(node),
            cursor: styleOf(node, "cursor"),
            bounds,
            viewport: docViewport,
            occluded: occludedNodes.has(node),
          });
          const resolvedRole = buttonInput ? "button" : isCanvas && role === "generic" ? "canvas" : role;
          push({
            frameId, backendNodeId, parentBackendNodeId, role: resolvedRole,
            ...(name ? { name } : {}),
            ...(tag === "A" && a["href"] !== undefined ? { href: a["href"] } : {}),
            ...(level ? { level: Number(level[1]) } : {}),
            ...(states.length ? { states } : {}),
            ...(bounds ? { bounds } : {}),
          });
          emittedNames.set(node, name);
        }
      }
      if (contentDoc !== undefined) walkDocument(contentDoc, childShift(node, contentDoc), visibleWithin(docViewport, boundsOf(node)));
    }
  };
  const inView = input.viewport !== undefined && input.viewport.width > 0 && input.viewport.height > 0 ? input.viewport : undefined;
  walkDocument(0, { x: 0, y: 0 }, inView && { ...inView, scrollX: finiteOr0(top?.scrollOffsetX), scrollY: finiteOr0(top?.scrollOffsetY) });
  // Frames of the frame tree with no document in the snapshot run out of process: cross-origin.
  for (const [frameId, parentFrameId] of frameParent) if (!seenFrames.has(frameId)) frames.push({ frameId, parentFrameId, omitted: "cross_origin" });

  return {
    draft: {
      ref: input.ref,
      surfaceGeneration: input.surfaceGeneration,
      url: top ? str(top.documentURL) : "",
      title: input.title,
      ...(detectedPdf ? { contentType: "application/pdf" as const } : {}),
      ...(top?.scrollOffsetX !== undefined && top.scrollOffsetY !== undefined ? { scroll: { x: top.scrollOffsetX, y: top.scrollOffsetY } } : {}),
      frames,
      elements,
      ...(omittedCap > 0 ? { omittedCap } : {}),
    },
    sensitiveValues,
  };
}
