// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider } from "../host/HostProvider.tsx";
import { connectClient, ScriptedTransport } from "../host/__tests__/clientFixtures.ts";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { V1I18n } from "../i18n.tsx";
import { knowLocalNode } from "../test/localFleet.ts";
import { WorkerGraph } from "./WorkerGraph.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const card = (id: string, parentId?: string) => blankCard(id, parentId ? "worker" : "user", id, "2026-12-31T00:00:00Z",
  { botId: null, parent: parentId ? { threadId: parentId, byItemId: id } : null, cwd: "/", model: "m" });
let cleanup: () => void;
afterEach(() => cleanup());

async function openGraph() {
  const { client, transport } = connectClient(new ScriptedTransport());
  knowLocalNode(client, "home");
  const lead = card("lead");
  const subId = transport.firstFrame("subscribe_cards").subId;
  transport.emit({ type: "card_changed", subId, card: lead });
  transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "cards", cardSeq: lead.cardSeq } });
  const publish = (send: () => void) => act(async () => {
    const changed = new Promise<void>(resolve => { const off = client.subscribeCards(() => { off(); resolve(); }); });
    send();
    await changed;
  });
  const change = (card: typeof lead) => publish(() => transport.emit({ type: "card_changed", subId, card }));
  const unwatch = client.watchThread(lead.id);
  transport.emit({ type: "thread_caught_up", subId: transport.firstFrame("subscribe_thread").subId,
    threadId: lead.id, cursor: { epoch: lead.epoch, seq: 0 }, nativeAgentsFrom: 1 });
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const navigate = vi.fn();
  cleanup = () => { act(() => root.unmount()); unwatch(); client.close(); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
    <V1I18n><WorkerGraph card={lead} threadId={lead.id} onOpenThread={navigate} /></V1I18n>
  </HostProvider>));
  await act(async () => container.querySelector("button")!.click());
  const graph = document.querySelector<HTMLElement>('[role="region"][aria-label="Worker graph"]')!;
  const button = (text: string) => [...graph.querySelectorAll("button")].find(b => b.textContent?.includes(text));
  return { client, transport, graph, publish, change, navigate, button };
}

it("shows stopped despite an earlier answer and reflects a new live run", async () => {
  const { button, change } = await openGraph();
  const worker = { ...card("audit", "lead"), latestRunOutcome: "stopped_by_person" as const, latestAnswerExcerpt: "Older answer" };
  await change(worker);
  expect(button("audit")?.textContent).toContain("Stopped");
  await change({ ...worker, cardSeq: worker.cardSeq + 1, status: "running", activeRunId: "new" });
  expect(button("audit")?.textContent).toContain("Running");
});

it("loads held workers independently from launches, retries and opens the scoped grandchild", async () => {
  const { client, transport, graph, publish, change, navigate, button } = await openGraph();
  const machine = { nodeId: "peer", name: "Peer" };
  await change({ ...card("QA"), machine, launchedBy: { threadId: "lead", kind: "launch", via: "thread_launch",
    environmentId: "home", environmentLabel: null, threadTitle: "lead" }, children: { total: 2, running: 0 } });
  const page = { parentThreadId: "QA", nodeId: "peer", projectId: null, before: "s", remaining: 2, totalCount: 2, subagents: true };
  act(() => client.projectPages.replace([page, { ...page, before: "l", remaining: 1, subagents: false }]));
  expect(button("Show 1 more")).toBeDefined();
  expect(graph.textContent).toContain("Show 2 more");
  act(() => button("Show 2 more")!.click());
  const request = () => transport.sentFrames("subscribe_cards").at(-1)!;
  expect(request().projectPage).toMatchObject({ kind: "children", parentThreadId: "QA", nodeId: "peer", before: "s", subagents: true });
  expect(button("Loading")?.disabled).toBe(true);
  await act(async () => transport.emit({ type: "error", subId: request().subId, code: "failed", message: "offline" }));
  expect(graph.querySelector('[role="alert"]')?.textContent).toBeTruthy();
  act(() => button("Retry")!.click());
  const subId = request().subId;
  await publish(() => {
    transport.emit({ type: "cards_changed", subId, cards: ["keyboard", "pointer"].map(id => ({ ...card(id, "QA"), machine })) });
    transport.emit({ type: "card_page", subId, pages: [{ ...page, remaining: 0, before: null }] });
  });
  expect(graph.querySelector('ul[aria-label="QA"]')?.querySelectorAll("button")).toHaveLength(2);
  expect(button("Show 1 more")).toBeDefined();
  await act(async () => button("keyboard")!.click());
  expect(navigate).toHaveBeenCalledWith(threadKey("keyboard", machine));
  expect(graph.isConnected).toBe(false);
});
