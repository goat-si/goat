// @vitest-environment jsdom
// PR-059: Settings > Bots & Channels for another machine reads that machine's bots every few seconds only while the
// window is visible; a hidden window reads them once when it shows again.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";

// One host client for the whole test, as HostProvider gives one per connection: RemoteBotsScope rebinds (and resets its
// state during render) when the host client changes (#5318), so a new object per render would loop.
const hoisted = vi.hoisted(() => {
  const command = vi.fn(async () => ({ ok: true, value: { bots: [] } }));
  return { command, client: { command } };
});
vi.mock("../../host/HostProvider.tsx", () => ({
  useHostContext: () => ({ client: hoisted.client }),
  ScopedClientProvider: ({ children }: { readonly children: ReactNode }) => children,
}));
vi.mock("../../host/hostCapabilityHook.ts", () => ({ useHostCapability: () => true }));
vi.mock("../../host/remoteBotsClient.ts", () => ({ remoteBotsClient: () => ({}) }));
vi.mock("../../providers/context.tsx", () => ({ ScopedProviderEntries: ({ children }: { readonly children: ReactNode }) => children }));
vi.mock("../../providers/machineProviders.ts", () => ({ useMachineProviders: () => ({ entries: [] }) }));

import { RemoteBotsScope } from "./RemoteBotsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let visibility: DocumentVisibilityState = "visible";
const setVisibility = (next: DocumentVisibilityState) => {
  visibility = next;
  document.dispatchEvent(new Event("visibilitychange"));
};

beforeEach(() => {
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  hoisted.command.mockClear();
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
});

afterEach(() => {
  vi.useRealTimers();
  delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
  document.body.innerHTML = "";
});

it("reads that machine's bots every five seconds only while the window is visible", async () => {
  const machine = { nodeId: "node-studio", name: "Studio" } as unknown as MachineRef;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(RemoteBotsScope, { machine, children: createElement("p", null, "bots") }));
  });
  expect(hoisted.command).toHaveBeenCalledTimes(1);
  expect(hoisted.command).toHaveBeenLastCalledWith({ type: "list_bots", machine });

  await act(async () => { vi.advanceTimersByTime(15_000); });
  expect(hoisted.command).toHaveBeenCalledTimes(4);

  setVisibility("hidden");
  await act(async () => { vi.advanceTimersByTime(60_000); });
  expect(hoisted.command).toHaveBeenCalledTimes(4);

  await act(async () => { setVisibility("visible"); });
  expect(hoisted.command).toHaveBeenCalledTimes(5);
  await act(async () => { vi.advanceTimersByTime(5_000); });
  expect(hoisted.command).toHaveBeenCalledTimes(6);

  await act(async () => root.unmount());
  await act(async () => { vi.advanceTimersByTime(30_000); });
  expect(hoisted.command).toHaveBeenCalledTimes(6);
});

it("switching to another machine reads that machine's bots and stops polling the first (#5318 scope reset)", async () => {
  const studio = { nodeId: "node-studio", name: "Studio" } as unknown as MachineRef;
  const mini = { nodeId: "node-mini", name: "Mini" } as unknown as MachineRef;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(RemoteBotsScope, { machine: studio, children: createElement("p", null, "bots") }));
  });
  expect(hoisted.command).toHaveBeenLastCalledWith({ type: "list_bots", machine: studio });

  await act(async () => {
    root.render(createElement(RemoteBotsScope, { machine: mini, children: createElement("p", null, "bots") }));
  });
  expect(hoisted.command).toHaveBeenLastCalledWith({ type: "list_bots", machine: { nodeId: "node-mini", name: "Mini" } });
  hoisted.command.mockClear();
  await act(async () => { vi.advanceTimersByTime(10_000); });
  expect(hoisted.command).toHaveBeenCalledTimes(2);
  for (const call of hoisted.command.mock.calls as unknown as Array<[{ machine: MachineRef }]>) {
    expect(call[0].machine.nodeId).toBe("node-mini");
  }
  await act(async () => root.unmount());
});
