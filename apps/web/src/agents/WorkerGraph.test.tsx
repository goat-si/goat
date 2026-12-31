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
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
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
  cleanup = () => { act(() => root.unmount()); unwatch(); client.close(); container.remove(); useRightPanelStore.setState({ byThreadKey: {} }); };
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
    <V1I18n><WorkerGraph card={lead} threadId={lead.id} onOpenThread={navigate} /></V1I18n>
  </HostProvider>));
  const graph = container;
  const button = (text: string) => [...graph.querySelectorAll("button")].find(b => b.textContent?.includes(text));
  const click = (text: string) => act(async () => button(text)!.click());
  return { client, transport, graph, publish, change, navigate, button, click };
}

it("keeps history collapsed and bounded as a stopped worker starts and finishes another run", async () => {
  const { button, change, click, graph, publish, transport } = await openGraph();
  const worker = { ...card("audit", "lead"), latestRunOutcome: "stopped_by_person" as const, latestAnswerExcerpt: "Older answer" };
  await change(worker);
  expect(button("audit")).toBeUndefined();
  await click("Previous agents");
  expect(button("audit")?.textContent).toContain("Stopped");
  await click("Previous agents");
  await publish(() => transport.emit({ type: "cards_changed", subId: transport.firstFrame("subscribe_cards").subId,
    cards: Array.from({ length: 180 }, (_, i) => ({ ...card("past-" + i, "lead"), latestRunOutcome: "completed" as const })) }));
  await change({ ...worker, cardSeq: worker.cardSeq + 1, status: "queued" });
  expect(button("audit")?.textContent).toContain("Queued");
  await change({ ...worker, cardSeq: worker.cardSeq + 2, status: "running", activeRunId: "new" });
  expect(button("audit")?.textContent).toContain("Running");
  expect(button("audit")?.textContent).toContain("SUB");
  expect(button("Previous agents")?.textContent).toContain("180");
  expect(button("past-")).toBeUndefined();
  await change({ ...worker, cardSeq: worker.cardSeq + 3, status: "needs_you", openAsks: 1, activeRunId: "new" });
  expect(button("audit")?.textContent).toContain("Waiting");
  await change({ ...worker, cardSeq: worker.cardSeq + 4, latestRunOutcome: "failed" });
  expect(button("audit")).toBeUndefined();
  expect(button("Previous agents")?.textContent).toContain("181");
  await click("Previous agents");
  expect(graph.querySelectorAll("button").length).toBeLessThan(24);
  expect(button("past-")).toBeDefined();
});

it("filters live branches, keeps hidden parents scoped and loads held rows only from history", async () => {
  const { client, transport, graph, publish, change, navigate, button, click } = await openGraph();
  const machine = { nodeId: "peer", name: "Peer" };
  const qa = { ...card("QA"), machine, launchedBy: { threadId: "lead", kind: "launch" as const, via: "thread_launch" as const,
    environmentId: "home", environmentLabel: null, threadTitle: "lead" }, children: { total: 3, running: 1 } };
  await change({ ...qa, status: "running", activeRunId: "qa-run" });
  await change({ ...card("active", "QA"), machine, status: "running", activeRunId: "child-run" });
  expect(graph.querySelector('ul[aria-label="QA"]')?.textContent).toContain("active");
  await click("Launched");
  expect(button("active")).toBeUndefined();
  await click("QA");
  expect(navigate).toHaveBeenCalledWith(threadKey("QA", machine));
  await click("Subagent");
  expect(button("active")?.textContent).toContain("QA");
  expect(graph.querySelector('ul[aria-label="QA"]')).toBeNull();
  await click("All");
  await change({ ...qa, cardSeq: qa.cardSeq + 1, latestRunOutcome: "completed" });
  expect(button("active")).toBeDefined();
  const page = { parentThreadId: "QA", nodeId: "peer", projectId: null, before: "s", remaining: 2, totalCount: 2, subagents: true };
  act(() => client.projectPages.replace([page, { ...page, before: "l", remaining: 1, subagents: false }]));
  expect(button("Show")).toBeUndefined();
  expect(button("Previous agents")?.textContent).toContain("4");
  await click("Previous agents");
  expect(button("Show 1 more")).toBeDefined();
  expect(button("Show 1 more")?.getAttribute("aria-label")).toContain("QA");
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
  expect(button("pointer")?.textContent).toContain("QA");
  expect(button("Show 1 more")).toBeDefined();
  await act(async () => button("keyboard")!.click());
  const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("lead"));
  expect(panel.surfaces.find(s => s.kind === "agents")).toMatchObject({
    threadId: threadKey("QA", machine), selectedAgentKey: "thread:" + threadKey("keyboard", machine),
  });
  expect(navigate).toHaveBeenCalledOnce();
});
