/**
 * Fixed 8-character password bullet masking for Accessibility trees and observed text
 * so password length never leaks through AX snapshots (parity with Rust `direct_cdp/redact.rs`).
 */

/** What every run of password mask glyphs becomes, whatever its length (Part 4-2 2.7). */
export const PASSWORD_VALUE_MASK = "\u2022".repeat(8);
export const FIXED_PASSWORD_MASK = PASSWORD_VALUE_MASK;

/**
 * Chromium masks a hidden password with one glyph per character: U+2022 on macOS and Linux, U+25CF on Windows,
 * and the -webkit-text-security shapes (U+25E6, U+25A0); U+2219 as the desktop observation's mask glyph.
 */
const isMaskGlyph = (code: number): boolean =>
  code === 0x2022 || code === 0x2219 || code === 0x25a0 || code === 0x25cf || code === 0x25e6;

/** One left-to-right pass: every run of at least minRun mask glyphs becomes PASSWORD_VALUE_MASK. */
function maskGlyphRuns(text: string, minRun: number): string {
  const parts: string[] = [];
  let copied = 0;
  for (let i = 0; i < text.length; ) {
    if (!isMaskGlyph(text.charCodeAt(i))) {
      i += 1;
      continue;
    }
    const start = i;
    while (i < text.length && isMaskGlyph(text.charCodeAt(i))) i += 1;
    if (i - start >= minRun) {
      parts.push(text.slice(copied, start), PASSWORD_VALUE_MASK);
      copied = i;
    }
  }
  if (parts.length === 0) return text;
  parts.push(text.slice(copied));
  return parts.join("");
}

export function maskPasswordBullets(text: string): string {
  return maskGlyphRuns(text, 2);
}

interface AxValueHolder {
  value?: unknown;
}

interface AxProperty {
  name?: unknown;
  value?: AxValueHolder;
}

type Obj = Record<PropertyKey, unknown>;

/**
 * Writes `obj[key] = value` in place when the object allows it; a frozen or read-only object (a cached CDP answer,
 * a frozen fixture) gets a shallow copy carrying the new value instead, so redaction never throws.
 */
function put<T extends object>(obj: T, key: PropertyKey, value: unknown): T {
  if (Reflect.set(obj, key, value)) return obj;
  if (Array.isArray(obj)) {
    const copy: unknown[] = obj.slice();
    copy[key as number] = value;
    return copy as T;
  }
  return { ...obj, [key]: value } as T;
}

function maskHolder(holder: unknown, mask: (text: string) => string): unknown {
  if (!holder || typeof holder !== "object") return holder;
  const current = (holder as AxValueHolder).value;
  if (typeof current !== "string") return holder;
  const next = mask(current);
  return next === current ? holder : put(holder, "value", next);
}

function isProtectedNode(properties: unknown): boolean {
  if (!Array.isArray(properties)) return false;
  for (const raw of properties) {
    if (!raw || typeof raw !== "object") continue;
    const prop = raw as AxProperty;
    const value = prop.value && typeof prop.value === "object" ? prop.value.value : undefined;
    if (prop.name === "protected" && value === true) return true;
    if (prop.name === "roleDescription" && typeof value === "string" && value.toLowerCase().includes("password")) {
      return true;
    }
  }
  return false;
}

function redactAxNode(rawNode: unknown): unknown {
  if (!rawNode || typeof rawNode !== "object") return rawNode;
  let node = rawNode as Obj;
  const isProtected = isProtectedNode(node["properties"]);
  // On a protected node a single glyph is a one-character password too; elsewhere a lone bullet is
  // page punctuation ("Home • Docs").
  const minRun = isProtected ? 1 : 2;
  const mask = (text: string): string => maskGlyphRuns(text, minRun);
  const maskValue = (text: string): string => (isProtected && text.length > 0 ? PASSWORD_VALUE_MASK : mask(text));
  for (const key of ["value", "name", "description"] as const) {
    const holder = node[key];
    const next = maskHolder(holder, key === "value" ? maskValue : mask);
    if (next !== holder) node = put(node, key, next);
  }
  const properties = node["properties"];
  if (Array.isArray(properties)) {
    let props: unknown[] = properties;
    for (let i = 0; i < props.length; i += 1) {
      const prop = props[i];
      if (!prop || typeof prop !== "object") continue;
      const holder = (prop as AxProperty).value;
      const nextHolder = maskHolder(holder, mask);
      if (nextHolder === holder) continue;
      const nextProp = put(prop, "value", nextHolder);
      if (nextProp !== prop) props = put(props, i, nextProp);
    }
    if (props !== properties) node = put(node, "properties", props);
  }
  return node;
}

/**
 * Masks the AX payload of any `Accessibility.*` read: `{ nodes: [...] }` (getFullAXTree, getPartialAXTree,
 * queryAXTree, getChildAXNodes, getAXNodeAndAncestors) and `{ node }` (getRootAXNode). One pass over every node and
 * string; a mutable payload is masked in place and a frozen one comes back as a redacted copy, so callers use the
 * return value.
 */
export function redactAxTreePasswords<T>(axTree: T): T {
  if (!axTree || typeof axTree !== "object") {
    return axTree;
  }
  let holder = axTree as Obj;
  const nodes = holder["nodes"];
  if (Array.isArray(nodes)) {
    let list: unknown[] = nodes;
    for (let i = 0; i < list.length; i += 1) {
      const node = list[i];
      const next = redactAxNode(node);
      if (next !== node) list = put(list, i, next);
    }
    if (list !== nodes) holder = put(holder, "nodes", list);
  }
  const single = holder["node"];
  const nextSingle = redactAxNode(single);
  if (nextSingle !== single) holder = put(holder, "node", nextSingle);
  return holder as T;
}

interface AxRelation {
  readonly relatedNodes?: ReadonlyArray<{ readonly backendDOMNodeId?: number }>;
}

interface AxNameSource {
  readonly type?: string;
  readonly superseded?: boolean;
  readonly value?: unknown;
  readonly attributeValue?: AxRelation;
  readonly nativeSource?: string;
  readonly nativeSourceValue?: AxRelation;
}

/** The parts of a CDP AXNode that say what its name was computed from. */
export interface AxNameNode {
  readonly nodeId?: string;
  readonly childIds?: ReadonlyArray<string>;
  readonly backendDOMNodeId?: number;
  readonly role?: { readonly value?: unknown };
  readonly name?: { readonly value?: unknown; readonly sources?: ReadonlyArray<AxNameSource> };
  readonly properties?: ReadonlyArray<{ readonly name?: unknown; readonly value?: { readonly value?: unknown } }>;
}

const TYPED_ROLES: ReadonlySet<unknown> = new Set(["textbox", "searchbox", "spinbutton"]);
/** A label larger than this is not compared with the name read from it: the name is dropped. */
const MAX_LABEL_NODES = 200;

/** Chromium says "richtext" or "plaintext". */
const holdsEditableText = (node: AxNameNode): boolean =>
  node.properties?.some(({ name, value }) => name === "editable" && Boolean(value?.value) && value?.value !== "false") === true;

const withoutSpace = (value: unknown): string => (typeof value === "string" ? value.replace(/\s+/gu, "") : "");

/** One frame's nodes, and what each one's name can be read from. */
interface NameGraph<T> {
  readonly childrenOf: (node: T) => ReadonlyArray<T | undefined>;
  readonly labelsOf: (source: AxNameSource) => ReadonlyArray<T | undefined>;
  readonly sourcesOf: (node: T) => ReadonlyArray<AxNameSource>;
}

function nameGraphOf<T extends AxNameNode>(nodes: ReadonlyArray<T>): NameGraph<T> {
  const byId = new Map<string | undefined, T>();
  const byBackendId = new Map<number | undefined, T>();
  for (const node of nodes) {
    byId.set(node.nodeId, node);
    if (!byBackendId.has(node.backendDOMNodeId)) byBackendId.set(node.backendDOMNodeId, node);
  }
  byId.delete(undefined);
  byBackendId.delete(undefined);
  return {
    childrenOf: (node) => (node.childIds ?? []).map((id) => byId.get(id)),
    labelsOf: (source) =>
      (source.attributeValue?.relatedNodes ?? source.nativeSourceValue?.relatedNodes ?? []).map((node) => byBackendId.get(node.backendDOMNodeId)),
    sourcesOf: (node) => (node.name?.sources ?? []).filter((source) => source.superseded !== true && source.value !== undefined),
  };
}

/** Adds what follow finds from every node of the set. A set yields what is added on the way, and nothing twice, so cycles end. */
function spread<T>(from: Set<T>, follow: (node: T) => ReadonlyArray<T | undefined>): Set<T> {
  for (const node of from) for (const next of follow(node)) if (next !== undefined) from.add(next);
  return from;
}

/** The text and image names under roots, without what withheld nodes hold. Null when that cannot be told. */
function shownText<T extends AxNameNode>(roots: ReadonlyArray<T | undefined>, graph: NameGraph<T>, withheld: ReadonlySet<T>, tainted: ReadonlySet<T>): string | null {
  const pending = roots.toReversed();
  const seen = new Set<T>();
  const shown: string[] = [];
  while (pending.length > 0) {
    const node = pending.pop();
    if (node === undefined || seen.size >= MAX_LABEL_NODES) return null;
    if (withheld.has(node) || seen.has(node)) continue;
    seen.add(node);
    const role = node.role?.value;
    const isImage = role === "image" || role === "img";
    if (isImage && tainted.has(node)) return null;
    if (isImage || role === "StaticText") shown.push(withoutSpace(node.name?.value));
    else for (const child of graph.childrenOf(node).toReversed()) pending.push(child);
  }
  return shown.join("");
}

/**
 * Empties every name that may hold typed text or text isMasked names, and calls the outermost generic rich editor a textbox.
 * A name read from around such nodes stays only when it is the text shown beside them. A label that is not among the nodes
 * cannot be checked, so its name goes. nodes are one frame's full tree. Adapted from Ovis (MIT, docs/PROVENANCE.md).
 */
export function omitEditableDerivedAxNames<T extends AxNameNode>(nodes: ReadonlyArray<T>, isMasked: (node: T) => boolean = () => false): T[] {
  const graph = nameGraphOf(nodes);
  const editors = nodes.filter((node) => holdsEditableText(node) || TYPED_ROLES.has(node.role?.value));
  const secret = new Set<T>([...editors, ...nodes.filter(isMasked)]);
  const insideEditor = spread(new Set([...secret].flatMap(graph.childrenOf).filter((node) => node !== undefined)), graph.childrenOf);
  /** The nodes whose name can take in the key's text: its parents, and what it labels. */
  const readers = new Map<T | undefined, T[]>();
  const omitted = new Set<T>();
  for (const node of nodes) {
    // The <title> of an SVG is the one relation Chromium reports without its element.
    const relations = graph.sourcesOf(node).filter((source) => source.type === "relatedElement" && source.nativeSource !== "title");
    const related = relations.map(graph.labelsOf);
    if (related.some((labels) => labels.length === 0 || labels.includes(undefined))) omitted.add(node);
    for (const read of [...graph.childrenOf(node), ...related.flat()]) {
      const known = readers.get(read);
      if (known === undefined) readers.set(read, [node]);
      else known.push(node);
    }
  }
  const tainted = spread(new Set<T>([...secret, ...insideEditor, ...omitted]), (node) => readers.get(node) ?? []);
  const withheld = new Set<T>([...secret, ...insideEditor]);
  const isDerived = (node: T) => (source: AxNameSource): boolean => {
    const from = source.type === "contents" ? [node] : source.type === "relatedElement" ? graph.labelsOf(source) : [];
    return from.some((each) => each !== undefined && tainted.has(each)) && shownText(from, graph, withheld, tainted) !== withoutSpace(node.name?.value);
  };
  for (const node of tainted) if (graph.sourcesOf(node).some(isDerived(node))) omitted.add(node);
  return nodes.map((node) => {
    const promoted = node.role?.value === "generic" && !insideEditor.has(node) && holdsEditableText(node);
    if (!promoted && !omitted.has(node)) return node;
    return { ...node, ...(promoted ? { role: { ...node.role, value: "textbox" } } : {}), ...(omitted.has(node) ? { name: { value: "" } } : {}) };
  });
}
