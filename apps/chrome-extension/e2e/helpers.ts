// Shared CDP/DOM assertion helpers for real-Chromium @goat2/chrome-extension E2E suites.
import * as assert from "node:assert/strict";

import { isRecord } from "../src/protocol.ts";
import { ChromeExtensionE2EHarness, waitForCondition } from "./bridge-harness.ts";

export const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

export function assertOkValue(
  res: {
    readonly ok: boolean;
    readonly value?: unknown;
    readonly error?: { readonly code: string; readonly message: string };
  },
  label: string,
): unknown {
  if (!res.ok) {
    throw new Error(`${label} failed: ${res.error?.code ?? "unknown"} — ${res.error?.message ?? ""}`);
  }
  return res.value;
}

export function assertOkResult(
  res: {
    readonly ok: boolean;
    readonly result?: unknown;
    readonly error?: { readonly code: string; readonly message: string };
  },
  label: string,
): Record<string, unknown> {
  if (!res.ok) {
    throw new Error(`${label} failed: ${res.error?.code ?? "unknown"} — ${res.error?.message ?? ""}`);
  }
  assert.ok(isRecord(res.result), `${label}: expected object result`);
  return res.result;
}

/** GOAT's control bar: the only element a test page has beside its head and body. */
export const CONTROL_BAR = "[...document.documentElement.children].find((el) => el.localName === 'div')";

export async function waitForTabReady(harness: ChromeExtensionE2EHarness, tabId: number): Promise<void> {
  await waitForCondition(
    `tab ${tabId} document.readyState === complete`,
    async () => {
      const res = await harness.cdpCall(tabId, "Runtime.evaluate", {
        // A new tab first shows an empty page, which is complete as well.
        expression: "location.href === 'about:blank' ? 'loading' : document.readyState",
        readOnly: true,
        returnByValue: true,
      });
      if (!res.ok || !isRecord(res.result)) return null;
      const inner = isRecord(res.result["result"]) ? res.result["result"] : {};
      return inner["value"] === "complete" ? true : null;
    },
    10_000,
    50,
  );
}

export async function evalTabValue<T = unknown>(
  harness: ChromeExtensionE2EHarness,
  tabId: number,
  expression: string,
  options: { readonly sessionId?: string; readonly readOnly?: boolean } = {},
): Promise<T> {
  const res = await harness.cdpCall(
    tabId,
    "Runtime.evaluate",
    {
      expression,
      returnByValue: true,
      ...(options.readOnly === true ? { readOnly: true } : {}),
    },
    options.sessionId,
  );
  const obj = assertOkResult(res, `Runtime.evaluate(${expression.slice(0, 40)})`);
  const inner = isRecord(obj["result"]) ? obj["result"] : {};
  return inner["value"] as T;
}

export async function dispatchMouseClick(
  harness: ChromeExtensionE2EHarness,
  tabId: number,
  x: number,
  y: number,
  sessionId?: string,
): Promise<void> {
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"] as const) {
    const res = await harness.cdpCall(
      tabId,
      "Input.dispatchMouseEvent",
      {
        type,
        x,
        y,
        button: "left",
        clickCount: type === "mouseMoved" ? 0 : 1,
      },
      sessionId,
    );
    assertOkResult(res, `Input.dispatchMouseEvent(${type})`);
  }
}

export interface DomNodeLike {
  readonly nodeId?: number;
  readonly nodeName?: string;
  readonly attributes?: readonly string[];
  readonly children?: readonly DomNodeLike[];
  readonly shadowRoots?: readonly (DomNodeLike & { readonly shadowRootType?: string })[];
}

export function getDomAttr(node: DomNodeLike, attrName: string): string | undefined {
  const attrs = node.attributes;
  if (!Array.isArray(attrs)) return undefined;
  for (let i = 0; i + 1 < attrs.length; i += 2) {
    if (attrs[i] === attrName) {
      return attrs[i + 1];
    }
  }
  return undefined;
}

export function findDomNode(
  node: DomNodeLike,
  predicate: (n: DomNodeLike) => boolean,
): DomNodeLike | null {
  if (predicate(node)) return node;
  if (Array.isArray(node.shadowRoots)) {
    for (const sr of node.shadowRoots) {
      const found = findDomNode(sr, predicate);
      if (found) return found;
    }
  }
  if (Array.isArray(node.children)) {
    for (const child of node.children) {
      const found = findDomNode(child, predicate);
      if (found) return found;
    }
  }
  return null;
}

export async function getNodeCenterViaBoxModel(
  harness: ChromeExtensionE2EHarness,
  tabId: number,
  nodeId: number,
): Promise<{ readonly x: number; readonly y: number }> {
  const border = await waitForCondition("DOM.getContentQuads", async () => {
    const box = assertOkResult(await harness.cdpCall(tabId, "DOM.getContentQuads", { nodeId }), "DOM.getContentQuads");
    const quad: unknown = Array.isArray(box["quads"]) ? box["quads"][0] : undefined;
    return Array.isArray(quad) && quad.length === 8 ? quad : null;
  }, 5_000, 50);
  const x0 = Number(border[0]);
  const y0 = Number(border[1]);
  const x2 = Number(border[4]);
  const y2 = Number(border[5]);
  return { x: (x0 + x2) / 2, y: (y0 + y2) / 2 };
}
