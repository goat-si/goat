// @vitest-environment jsdom
// The host connection epoch (useHostConnectionEpoch): -1 while not open, the reconnect count while open, updated from
// subscribeConnection; and safe for partial host-client doubles that have neither getSnapshot nor subscribe (#5318
// broke GithubAccountPicker.browser.test.tsx with "client.getSnapshot is not a function").
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { HostClient } from "./client.ts";
import { useHostConnectionEpoch } from "./useHostConnectionEpoch.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const seen: number[] = [];
function Probe({ client }: { readonly client: HostClient | null }) {
  seen.push(useHostConnectionEpoch(client));
  return null;
}

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  seen.length = 0;
});

function render(client: HostClient | null) {
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  act(() => root.render(createElement(Probe, { client })));
  cleanup = () => {
    act(() => root.unmount());
    node.remove();
  };
}

it("is -1 without a client", () => {
  render(null);
  expect(seen.at(-1)).toBe(-1);
});

it("follows the connection: -1 while not open, the reconnect count while open", () => {
  let snapshot: { connection?: string; disconnectCount?: number } = { connection: "connecting" };
  const listeners = new Set<() => void>();
  const client = {
    getSnapshot: () => snapshot,
    subscribeConnection: (cb: () => void) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  } as unknown as HostClient;
  render(client);
  expect(seen.at(-1)).toBe(-1);
  act(() => {
    snapshot = { connection: "open", disconnectCount: 2 };
    for (const cb of listeners) cb();
  });
  expect(seen.at(-1)).toBe(2);
});

it("treats a partial host-client double without getSnapshot or subscribe as connected, without throwing", () => {
  const partial = { forgeProviders: async () => ({ ok: true }) } as unknown as HostClient;
  expect(() => render(partial)).not.toThrow();
  expect(seen.at(-1)).toBe(0);
});
