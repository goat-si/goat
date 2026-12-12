/**
 * Fixed 8-character password bullet masking for Accessibility trees and observed text
 * so password length never leaks through AX snapshots (parity with Rust `direct_cdp/redact.rs`).
 */

export const FIXED_PASSWORD_MASK = "\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022";

/**
 * Chromium masks a hidden password with one glyph per character: U+2022 on macOS and Linux, U+25CF on Windows,
 * and the -webkit-text-security shapes (U+25E6, U+25A0); U+2219 as the desktop observation's MASK_GLYPH_RUN.
 */
const PASSWORD_BULLET_RUN_RE = /[\u2022\u2219\u25A0\u25CF\u25E6]{2,}/g;
/** Any run, a single glyph too: on a protected (password) node every glyph stands for a hidden character. */
const PROTECTED_BULLET_RUN_RE = /[\u2022\u2219\u25A0\u25CF\u25E6]+/g;

export function maskPasswordBullets(text: string): string {
  if (!PASSWORD_BULLET_RUN_RE.test(text)) {
    return text;
  }
  PASSWORD_BULLET_RUN_RE.lastIndex = 0;
  return text.replace(PASSWORD_BULLET_RUN_RE, FIXED_PASSWORD_MASK);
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
    const mask = (text: string): string =>
      isProtected ? text.replace(PROTECTED_BULLET_RUN_RE, FIXED_PASSWORD_MASK) : maskPasswordBullets(text);
    if (node.value && typeof node.value.value === "string") {
      node.value.value =
        isProtected && node.value.value.length > 0 ? FIXED_PASSWORD_MASK : mask(node.value.value);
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
