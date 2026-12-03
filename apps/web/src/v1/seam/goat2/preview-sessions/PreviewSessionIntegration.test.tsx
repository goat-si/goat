// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";
import { collectComputerUseSessions } from "./useComputerUseSessions.ts";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { openGoat2BrowserTab } from "../../previewStateStore.ts";
import { useRightPanelStore, selectThreadRightPanelState } from "../../../rightPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

vi.mock("../../assets/assetUrls.ts", () => ({ useAssetUrls: (_env: unknown, resources: unknown[]) => resources.map(() => "https://example.test/screen.png"), useAssetUrlState: () => ({ _tag: "Failure" }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | undefined;
afterEach(() => { unmount?.(); unmount = undefined; vi.restoreAllMocks(); });

it("renders host sessions, routes each Stop to its own thread, and takes over or resumes host-wide", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  const image = { attachmentId: "pic", mimeType: "image/png", width: 320, height: 240, byteLen: 4 };
  for (const [id, target] of [["app-thread", { kind: "app", label: "Notes" }], ["tab-thread", { kind: "tab", label: "example.test" }]] as const) {
    state.cards[id] = { ...thread_card__example, id, title: id, activeRunId: `run-${id}`, status: "running", archivedAt: null, fenced: null, machine: null } as never;
    const runId = `run-${id}`;
    const call = item(id, runId, `call-${id}`, now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [target] } } });
    const cell = item(id, runId, `cell-${id}`, now, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
    state.threads[id] = { ...emptyThread(id, null), lines: [line(1, now, { type: "item.completed", runId, engineLocator: null, item: call }), line(2, now, { type: "item.completed", runId, engineLocator: null, item: cell })], running: { current: item(id, runId, "current", now, { type: "dynamic_tool", toolName: "goat_screen_run" }) } };
  }
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {}, command: vi.fn().mockResolvedValue({ ok: true }), stopComputerUse: vi.fn().mockResolvedValue({ ok: true }), resumeComputerUse: vi.fn().mockResolvedValue({ ok: true }) };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("tab-thread"));
  openGoat2BrowserTab(ref, "tab-one", "https://example.test/page");
  const opened = vi.fn();
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack onOpenThread={opened} /></HostProvider>));
  const sections = [...container.querySelectorAll("article")];
  expect(sections).toHaveLength(2);
  const app = sections.find((section) => section.textContent?.includes("Notes"))!;
  const tab = sections.find((section) => section.textContent?.includes("example.test"))!;
  expect(app.querySelector("img")?.getAttribute("src")).toBe("https://example.test/screen.png");
  await act(async () => app.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Stop"]')!.click());
  expect(client.command.mock.calls).toEqual([[{ type: "stop_thread", threadId: "app-thread" }], [{ type: "stop_thread", threadId: "tab-thread" }]]);
  await act(async () => tab.querySelector<HTMLButtonElement>('[aria-label="Take over"]')!.click());
  expect(client.stopComputerUse).toHaveBeenCalledWith("Taken over by you");
  expect(opened).toHaveBeenCalledWith("tab-thread");
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId).toBe("browser:tab-one");
  snapshot = { ...snapshot, computerUseState: { emergencyStopped: true } };
  await act(async () => { for (const listener of listeners) listener(); });
  expect(container.textContent).toContain("Paused, you’re in control");
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Resume"]')!.click());
  expect(client.resumeComputerUse).toHaveBeenCalledOnce();
});


it("expires completed targets after 60 seconds, isolates runs, and preserves their latest image while another cell runs", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "current", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const image = { attachmentId: "recent", mimeType: "image/png", width: 10, height: 10, byteLen: 10 };
  const call = item("t", "current", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Notes" }] } } });
  const cell = item("t", "current", "cell", at, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, at, { type: "item.completed", runId: "current", engineLocator: null, item: call }), line(2, at, { type: "item.completed", runId: "current", engineLocator: null, item: cell })], running: { active: { ...call, id: "active" } } };
  const current = collectComputerUseSessions(state, [], Date.parse(at) + 59_000);
  expect(current).toHaveLength(1);
  expect(current[0]?.imageRef?.attachmentId).toBe("recent");
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 60_001)).toEqual([]);
  state.cards.t = { ...state.cards.t!, activeRunId: "new-run" };
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 1)).toEqual([]);
});
it("shows a card under the running cell's title before the cell names its targets", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const running = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", title: "Calculator 2+3" });
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: running } };
  const cards = collectComputerUseSessions(state, [], Date.parse(at) + 1_000);
  expect(cards.map((card) => [card.target, card.kind, card.status])).toEqual([["Calculator 2+3", "desktop", "working"]]);
  state.threads.t.running = {};
  expect(collectComputerUseSessions(state, [], Date.parse(at) + 2_000)).toEqual([]);
});

it("keeps one preview card when a running cell and its cursor name the same session", () => {
  const state = emptyState();
  const at = "2026-12-03T00:00:00.000Z";
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const running = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", title: "Calculator 2+3" });
  state.threads.t = { ...emptyThread("t", null), lines: [], running: { call: running } };
  const app = collectComputerUseSessions(state, [{ threadId: "t", targetId: "native-app", label: "Calculator · acting", phase: "acting", runId: "run" }], Date.parse(at) + 1_000);
  expect(app.map((card) => [card.target, card.kind])).toEqual([["Calculator", "desktop"]]);
  const browser = collectComputerUseSessions(state, [{ threadId: "t", targetId: "tab:tab-one", label: "example.com · acting", phase: "acting", runId: "run" }], Date.parse(at) + 1_000);
  expect(browser.map((card) => [card.target, card.kind])).toEqual([["example.com", "browser"]]);
});

it("gives a repeated target a new identity for a new run", () => {
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "run-one", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  state.threads.t = emptyThread("t", null);
  const cursor = { threadId: "t", targetId: "native-app", label: "Calendar · acting", phase: "acting", runId: "run-one" };
  const first = collectComputerUseSessions(state, [cursor], Date.now())[0];
  state.cards.t = { ...state.cards.t!, activeRunId: "run-two" };
  const second = collectComputerUseSessions(state, [{ ...cursor, runId: "run-two" }], Date.now())[0];
  expect(first).toBeDefined(); expect(second).toBeDefined(); expect(second!.id).not.toBe(first!.id);
});


it("hides the docked stack for an open empty right-panel launcher", async () => {
  const now = new Date().toISOString();
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", title: "Thread", activeRunId: "r", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "r", "call", now, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "app", label: "Calendar" }] } } });
  state.threads.t = { ...emptyThread("t", null), lines: [line(1, now, { type: "item.completed", runId: "r", engineLocator: null, item: call })] };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const client = { setDocumentHidden: () => {}, getSnapshot: () => snapshot, subscribe: () => () => {}, watchThread: () => () => {}, subscribeAgentCursor: () => () => {}, subscribeAgentCursorReset: () => () => {} };
  const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t"));
  const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
  try {
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><PreviewSessionStack threadId="t" onOpenThread={() => {}} /></HostProvider>));
    expect(container.querySelector("article")).not.toBeNull();
    await act(async () => useRightPanelStore.getState().show(ref));
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId).toBeNull();
    expect(container.querySelector("article")).toBeNull();
  } finally { await act(async () => { useRightPanelStore.getState().close(ref); root.unmount(); }); container.remove(); }
});
