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
