// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { useComposerDock } from "./useDock.tsx";

const captured = vi.hoisted(() => ({ resolve: null as null | ((body: { requestId: string; outcome: string }) => Promise<string | null>) }));
vi.mock("../surfaces.ts", () => ({ V1Boundary: ({ children }: { children: unknown }) => children, useV1RequestDock: (input: { resolve: typeof captured.resolve }) => {
  captured.resolve = input.resolve;
  return { active: null, drawer: null, primary: null, missingItems: false };
} }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("shows localized peer update guidance when remote control is outdated", async () => {
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "remote_outdated", message: "old", retryable: false } });
  function Dock() { useComposerDock({ threadId: "t", machine: { nodeId: "peer", name: "Studio" }, openRequests: [], requestItems: {}, hasOlder: false, draft: "", setDraft: () => {}, locale: "en" }); return null; }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: () => new Date() }, children: createElement(Dock) })));
  expect(await captured.resolve!({ requestId: "r", outcome: "accept" })).toBe("Update GOAT 2 on Studio to view and answer its requests.");
  expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "resolve_request", threadId: "t", machine: { nodeId: "peer", name: "Studio" } }), expect.any(String));
  act(() => root.unmount());
  client.close();
});
