// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio also covers what activeProjectionController.ts keeps of a cursor and how useComputerUseSessions.ts matches a call to its tab
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, onTestFinished, vi } from "vitest";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { item, line } from "../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { collectComputerUseSessions } from "./useComputerUseSessions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const START = Date.parse("2027-01-01T00:00:00.000Z");
type Call = { readonly label: string; readonly engine?: string };

/** One running turn in a window: the host's transcript, its cursors and the cards on screen. */
async function openTurn(prefix = "chrome:work:") {
  usePreviewSessionStack.setState(usePreviewSessionStack.getInitialState());
  vi.useFakeTimers({ toFake: ["Date"], now: START });
  const call = (id: string, label?: string) =>
    item("t-ext", "run", id, new Date().toISOString(), { type: "dynamic_tool", toolName: "goat_screen_run", ...(label ? { outputMeta: { screenRun: { targets: [{ kind: "tab", label }] } } } : {}) });
  const state = emptyState();
  state.cards["t-ext"] = { ...thread_card__example, id: "t-ext", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  let view = { ...emptyThread("t-ext", "s-ext"), caughtUp: true, running: { call: call("call") } as ReturnType<typeof emptyThread>["running"] };
  const publish = () => { snapshot = { ...snapshot, state: { ...state, threads: { "t-ext": view } } }; for (const listener of listeners) listener(); };
  let snapshot = { state: { ...state, threads: { "t-ext": view } }, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const cursors = new Set<(event: unknown) => void>();
  const resets = new Set<(threadId: string | null) => void>();
  const subscribeTo = <T,>(set: Set<T>) => (listener: T) => { set.add(listener); return () => set.delete(listener); };
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot, watchThread: () => () => {},
    subscribe: subscribeTo(listeners), subscribeAgentCursor: subscribeTo(cursors), subscribeAgentCursorReset: subscribeTo(resets),
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  onTestFinished(async () => { await act(async () => root.unmount()); vi.useRealTimers(); });
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><AgentScreenCardsToggle threadId="t-ext" /><PreviewSessionStack threadId="t-ext" onOpenThread={() => {}} /></HostProvider>,
  ));
  return {
    container,
    names: () => [...container.querySelectorAll("article")].map((article) => article.getAttribute("aria-label")),
    cursor: (tab: number, phase: string, sequence = 2) => act(async () => { for (const listener of cursors) listener({ threadId: "t-ext", snapshot: { identity: { targetId: prefix + tab, runId: "run", sequence }, phase } }); }),
    reset: () => act(async () => { for (const listener of resets) listener(null); }),
    /** A call finishes, and the next one is already running. */
    finish: ({ label, engine }: Call) => act(async () => {
      vi.setSystemTime(Date.now() + 1_000);
      const at = new Date().toISOString();
      const id = "call-" + view.lines.length;
      const completed = (each: ReturnType<typeof item>) => line(view.lines.length + 1, at, { type: "item.completed", runId: "run", engineLocator: null, item: each });
      view = { ...view, lines: [...view.lines, completed(call(id, label))] };
      if (engine) view = { ...view, lines: [...view.lines, completed(item("t-ext", "run", id + "-cell", at, { type: "screen_cell", toolItemId: id, cellId: id, engine, images: [] } as never))] };
      publish();
    }),
  };
}

it.each(["tab:chrome:work:", "chrome:work:", "tab:aside:22222222:", "aside:22222222:"])("shows each tab the extension drives (%s) once, between clicks and across sites, until its cursor is hidden", async (prefix) => {
  const { container, names, cursor, finish } = await openTurn(prefix);
  for (const phase of ["thinking", "acting", "resting"]) {
    await cursor(7, phase);
    expect(names()).toEqual(["Browser: Working"]);
  }
  expect(container.querySelector('button[aria-label="Agents on screen"]')).not.toBeNull();
  expect(container.querySelector('button[aria-label="Stop all screen sessions"]')).not.toBeNull();
  expect(container.querySelector('article [aria-label="Take over"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());

  await finish({ label: "a.test" });
  await finish({ label: "b.test" });
  expect(names()).toEqual(["b.test: Working"]);
  await cursor(7, "yielded");
  expect(names()).toEqual(["b.test: Paused"]);

  await cursor(8, "thinking", 1);
  await cursor(7, "acting");
  expect(names()).toEqual(["b.test: Working", "Browser: Working"]);
  expect(container.querySelector("article")?.querySelector('[aria-label="Unpin"]')).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Unpin"]')!.click());
  await cursor(7, "hidden");
  await cursor(8, "hidden");
  await cursor(9, "acting");
  expect(names()).toEqual(["Browser: Working"]);
});

it("keeps a card for the running call after the extension tab closes", async () => {
  const { container, names, cursor, finish } = await openTurn();
  await cursor(7, "acting");
  await finish({ label: "a.test" });
  await cursor(7, "hidden");
  expect(names()).toEqual(["Screen activity: Working"]);
  expect(container.querySelector('button[aria-label="Agents on screen"]')).not.toBeNull();
});

it("keeps each tab's site when the cursors are sent again after a reconnect", async () => {
  const { names, cursor, finish, reset } = await openTurn();
  await cursor(7, "acting");
  await finish({ label: "bank.test" });
  await reset();
  await cursor(7, "resting");
  expect(names()).toEqual(["bank.test: Working"]);

  await cursor(7, "hidden");
  await reset();
  await cursor(8, "acting");
  expect(names()).toEqual(["Browser: Working"]);
});

it("names no site rather than the wrong one for tabs that opened while the thread was out of view", async () => {
  const { names, cursor, finish, reset } = await openTurn();
  await cursor(7, "acting");
  await finish({ label: "bank.test" });
  await reset();
  await finish({ label: "news.test" });
  await cursor(7, "resting");
  await cursor(8, "resting", 5);
  expect(names()).toEqual(["Browser, Tab 1: Working", "Browser, Tab 2: Working"]);
  await finish({ label: "mail.test" });
  expect(names()).toEqual(["Browser, Tab 1: Working", "Browser, Tab 2: Working"]);
});

it("leaves the calls of other browser engines out of the extension tab's card", async () => {
  const { names, cursor, finish } = await openTurn();
  await cursor(7, "acting");
  await finish({ label: "a.test", engine: "chrome" });
  for (const engine of ["builtin", "aside"]) {
    await finish({ label: engine + "-docs.test", engine });
  }
  expect(names()).toContain("a.test: Working");
  expect(names()).toEqual(expect.arrayContaining(["builtin-docs.test: Stopped", "aside-docs.test: Stopped"]));

  const aside = await openTurn("aside:22222222:");
  await aside.cursor(8, "acting");
  await aside.finish({ label: "aside-app.test", engine: "aside" });
  await aside.finish({ label: "chrome-docs.test", engine: "chrome" });
  expect(aside.names()).toContain("aside-app.test: Working");
  expect(aside.names()).toContain("chrome-docs.test: Stopped");
});

it("keeps the screenshot of a call that named no tab on the extension tab's card", () => {
  const at = new Date(START).toISOString();
  const image = { attachmentId: "shot", mimeType: "image/png", width: 10, height: 10, byteLen: 10 };
  const state = emptyState();
  state.cards.t = { ...thread_card__example, id: "t", activeRunId: "run", archivedAt: null, fenced: null, machine: null } as never;
  const call = item("t", "run", "call", at, { type: "dynamic_tool", toolName: "goat_screen_run", outputMeta: { screenRun: { targets: [{ kind: "tab", label: "a.test" }] } } });
  const cell = item("t", "run", "cell", at, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [image] });
  state.threads.t = { ...emptyThread("t", null), lines: [call, cell].map((each, index) => line(index + 1, at, { type: "item.completed", runId: "run", engineLocator: null, item: each })) };
  const cards = collectComputerUseSessions(state, [{ threadId: "t", runId: "run", targetId: "chrome:7", phase: "acting", since: 0 }], START + 1);
  expect(cards).toEqual([expect.objectContaining({ tabId: "chrome:7", target: "a.test", status: "working", imageRef: expect.objectContaining({ attachmentId: "shot" }) })]);
});
