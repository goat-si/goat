/**
 * Fixed 8-character password bullet masking for Accessibility trees and observed text
 * so password length never leaks through AX snapshots (parity with Rust `direct_cdp/redact.rs`).
 */

export const FIXED_PASSWORD_MASK = "\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022";

const PASSWORD_BULLET_RUN_RE = /[\u2022\u25CF\u25E6\u25A0]{2,}/g;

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

export function redactAxTreePasswords<T>(axTree: T): T {
  if (!axTree || typeof axTree !== "object") {
    return axTree;
  }
  const nodes = (axTree as { nodes?: unknown }).nodes;
  if (!Array.isArray(nodes)) {
    return axTree;
  }
  for (const rawNode of nodes) {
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

    if (node.value && typeof node.value.value === "string") {
      node.value.value =
        isProtected && node.value.value.length > 0
          ? FIXED_PASSWORD_MASK
          : maskPasswordBullets(node.value.value);
    }
    if (node.name && typeof node.name.value === "string") {
      node.name.value = maskPasswordBullets(node.name.value);
    }
    if (node.description && typeof node.description.value === "string") {
      node.description.value = maskPasswordBullets(node.description.value);
    }
    if (Array.isArray(node.properties)) {
      for (const prop of node.properties) {
        if (prop.value && typeof prop.value.value === "string") {
          prop.value.value = maskPasswordBullets(prop.value.value);
        }
      }
    }
  }
  return axTree;
}
