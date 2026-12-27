// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { connectedClient, makeBotCard, threadSubId } from "../bot-home/botChatTestHarness.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { deriveThreadCached } from "../host/HostProvider.tsx";
import { useComposerDock } from "./useDock.tsx";

const captured = vi.hoisted(() => ({ activeRequestId: null as string | null, submitted: [] as Array<string | undefined>, scope: null as string | null, resolve: null as null | ((body: { requestId: string; outcome: string }) => Promise<string | null>) }));
vi.mock("../surfaces.ts", () => ({ V1Boundary: ({ children }: { children: unknown }) => children, useV1RequestDock: (input: { draftScope: string; resolve: typeof captured.resolve }) => {
  captured.scope = input.draftScope;
  captured.resolve = input.resolve;
  return { active: captured.activeRequestId ? "approval" : null, activeRequestId: captured.activeRequestId, submit: async (text?: string) => { captured.submitted.push(text); return true; }, error: null, drawer: null, primary: null, missingItems: false };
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

it("keeps a typed yes also when comments or a window ride after it, and only then", async () => {
  const { client } = connectedClient(makeBotCard("t"));
  let dock!: ReturnType<typeof useComposerDock>;
  const request = { requestId: "r", runId: null, itemId: null, kind: "approval", summary: "Confirm" } as never;
  function Dock({ draft }: { readonly draft: string }) { dock = useComposerDock({ threadId: "t", openRequests: [request], requestItems: {}, hasOlder: false, draft, setDraft: () => {}, locale: "en" }); return null; }
  const root = createRoot(document.createElement("div"));
  const show = (draft: string) => act(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}><Dock draft={draft} /></HostProvider>));
  const send = async (text?: string) => { let goesOut = false; await act(async () => { goesOut = await dock.beforeSend(text); }); return goesOut; };
  captured.activeRequestId = "r";
  show("Yes!");
  for (const text of [undefined, "Yes!", "Yes!\n\n<window>Notes</window>"]) expect(await send(text)).toBe(false);
  expect(dock.error).toBe("To approve this request, use the button on its card.");
  // From the side chat, while this box holds something else.
  show("Not yet");
  expect(dock.error).toBeNull();
  expect(await send("yes")).toBe(false);
  expect(captured.submitted).toEqual([]);
  for (const text of ["Not yet", "Yes! and tag it"]) expect(await send(text)).toBe(true);
  expect(captured.submitted).toEqual(["Not yet", "Yes! and tag it"]);
  captured.activeRequestId = null;
  act(() => root.unmount());
  client.close();
});
