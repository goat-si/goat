// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { connectedClient, makeBotCard, threadSubId } from "../bot-home/botChatTestHarness.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { deriveThreadCached } from "../host/HostProvider.tsx";
import { useComposerDock } from "./useDock.tsx";

const captured = vi.hoisted(() => ({ scope: null as string | null, resolve: null as null | ((body: { requestId: string; outcome: string }) => Promise<string | null>) }));
vi.mock("../surfaces.ts", () => ({ V1Boundary: ({ children }: { children: unknown }) => children, useV1RequestDock: (input: { draftScope: string; resolve: typeof captured.resolve }) => {
  captured.scope = input.draftScope;
  captured.resolve = input.resolve;
  return { active: null, drawer: null, primary: null, missingItems: false };
} }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("shows localized peer update guidance when remote control is outdated", async () => {
  const machine = { nodeId: "peer", name: "Studio" };
  const { client, transport } = connectedClient(makeBotCard("t", { machine }));
  const key = threadKey("t", machine);
  const end = client.watchThread(key);
  const subId = threadSubId(transport);
  transport.emit({ type: "thread_event", threadId: "t", machine, subId, line: {
    v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "request.opened",
    requestId: "r", runId: null, itemId: null, kind: "approval", summary: "Confirm",
  } });
  transport.emit({ type: "thread_caught_up", threadId: "t", machine, subId, cursor: { epoch: "e1", seq: 1 } });
  const { openRequests } = deriveThreadCached(client.getSnapshot().state.threads[key]);
  const command = vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "remote_outdated", message: "old", retryable: false } });
  function Dock() { useComposerDock({ threadId: "t", machine: { nodeId: "peer", name: "Studio" }, openRequests, requestItems: {}, hasOlder: false, draft: "", setDraft: () => {}, locale: "en" }); return null; }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: () => new Date() }, children: createElement(Dock) })));
  expect(await captured.resolve!({ requestId: "r", outcome: "accept" })).toBe("Update GOAT 2 on Studio to view and answer its requests.");
  expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "resolve_request", threadId: "t", machine: { nodeId: "peer", name: "Studio" } }), expect.any(String));
  const stale = captured.resolve!;
  act(() => { transport.setState("closed"); transport.setState("open"); });
  await stale({ requestId: "r", outcome: "accept" });
  expect(command).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
  end();
  client.close();
});

it("never reuses set-aside messages on the next client's same thread", () => {
  function Dock() { useComposerDock({ threadId: "t", openRequests: [], requestItems: {}, hasOlder: false, draft: "", setDraft: () => {} }); return null; }
  const render = () => {
    const { client } = connectedClient(makeBotCard("t"));
    const root = createRoot(document.createElement("div"));
    act(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}><Dock /></HostProvider>));
    const key = captured.scope;
    act(() => root.unmount());
    client.close();
    return key;
  };
  expect(render()).not.toBe(render());
});
