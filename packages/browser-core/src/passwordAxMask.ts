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

interface AxNode {
  value?: AxValueHolder;
  name?: AxValueHolder;
  description?: AxValueHolder;
  properties?: AxProperty[];
}

/**
 * Masks the AX payload of any `Accessibility.*` read in place: `{ nodes: [...] }` (getFullAXTree, getPartialAXTree,
 * queryAXTree, getChildAXNodes, getAXNodeAndAncestors) and `{ node }` (getRootAXNode).
 */
export function redactAxTreePasswords<T>(axTree: T): T {
  if (!axTree || typeof axTree !== "object") {
    return axTree;
  }
  const holder = axTree as { nodes?: unknown; node?: unknown };
  const nodes = Array.isArray(holder.nodes) ? holder.nodes : [];
  const all = holder.node && typeof holder.node === "object" ? [...nodes, holder.node] : nodes;
  for (const rawNode of all) {
    if (!rawNode || typeof rawNode !== "object") {
      continue;
    }
    const node = rawNode as AxNode;
    const isProtected =
      Array.isArray(node.properties) &&
      node.properties.some((prop) => {
        if (prop.name === "protected" && prop.value?.value === true) {
          return true;
        }
        if (
          prop.name === "roleDescription" &&
          typeof prop.value?.value === "string" &&
          prop.value.value.toLowerCase().includes("password")
        ) {
          return true;
        }
        return false;
      });

    // On a protected node a single glyph is a one-character password too; elsewhere a lone bullet is
    // page punctuation ("Home • Docs").
    const minRun = isProtected ? 1 : 2;
    const mask = (text: string): string => maskGlyphRuns(text, minRun);
    if (node.value && typeof node.value.value === "string") {
      node.value.value =
        isProtected && node.value.value.length > 0 ? PASSWORD_VALUE_MASK : mask(node.value.value);
    }
    if (node.name && typeof node.name.value === "string") {
      node.name.value = mask(node.name.value);
    }
    if (node.description && typeof node.description.value === "string") {
      node.description.value = mask(node.description.value);
    }
    if (Array.isArray(node.properties)) {
      for (const prop of node.properties) {
        if (prop.value && typeof prop.value.value === "string") {
          prop.value.value = mask(prop.value.value);
        }
      }
    }
  }
  return axTree;
}
