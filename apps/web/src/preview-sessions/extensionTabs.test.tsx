// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, onTestFinished, vi } from "vitest";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { item, line } from "../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
import { PreviewSessionStack } from "./PreviewSessionStack.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const call = (id: string, at: string, label?: string) =>
  item("t-ext", "run", id, at, { type: "dynamic_tool", toolName: "goat_screen_run", ...(label ? { outputMeta: { screenRun: { targets: [{ kind: "tab", label }] } } } : {}) });

it.each(["tab:chrome:work:", "chrome:work:"])("shows each tab the extension drives (%s) once, between clicks and across sites, until its cursor is hidden", async (prefix) => {
  const start = Date.now();
  vi.useFakeTimers({ toFake: ["Date"], now: start });
  const state = emptyState();
  state.cards["t-ext"] = { ...thread_card__example, id: "t-ext", activeRunId: "run", status: "running", archivedAt: null, fenced: null, machine: null } as never;
  const view = { ...emptyThread("t-ext", "s-ext"), caughtUp: true };
  state.threads["t-ext"] = { ...view, running: { call: call("call", new Date().toISOString()) } };
  let snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  const listeners = new Set<() => void>();
  const cursors = new Set<(event: unknown) => void>();
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => snapshot, watchThread: () => () => {}, subscribeAgentCursorReset: () => () => {},
    subscribe: (listener: () => void) => { listeners.add(listener); return () => listeners.delete(listener); },
    subscribeAgentCursor: (listener: (event: unknown) => void) => { cursors.add(listener); return () => cursors.delete(listener); },
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  onTestFinished(async () => { await act(async () => root.unmount()); vi.useRealTimers(); });
  await act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}><AgentScreenCardsToggle threadId="t-ext" /><PreviewSessionStack threadId="t-ext" onOpenThread={() => {}} /></HostProvider>,
  ));
  const names = () => [...container.querySelectorAll("article")].map((article) => article.getAttribute("aria-label"));
  const cursor = (tab: number, phase: string) => act(async () => { for (const listener of cursors) listener({ threadId: "t-ext", snapshot: { identity: { targetId: `${prefix}${tab}`, runId: "run" }, phase } }); });
  for (const phase of ["thinking", "acting", "resting"]) {
    await cursor(7, phase);
    expect(names()).toEqual(["Browser: Working"]);
  }
  expect(container.querySelector('button[aria-label="Agents on screen"]')).not.toBeNull();
  expect(container.querySelector('button[aria-label="Stop all screen sessions"]')).not.toBeNull();
  expect(container.querySelector('article [aria-label="Take over"]')).toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Pin"]')!.click());

  const lines = ["a.test", "b.test"].map((label, index) => {
    const at = new Date(start + 1_000 * (index + 1)).toISOString();
    return line(index + 1, at, { type: "item.completed", runId: "run", engineLocator: null, item: call(`call-${label}`, at, label) });
  });
  vi.setSystemTime(start + 3_000);
  snapshot = { ...snapshot, state: { ...state, threads: { "t-ext": { ...view, lines } } } };
  await act(async () => { for (const listener of listeners) listener(); });
  expect(names()).toEqual(["b.test: Working"]);
  await cursor(7, "yielded");
  expect(names()).toEqual(["b.test: Paused"]);

  await cursor(8, "acting");
  await cursor(7, "acting");
  expect(names()).toEqual(["b.test: Working", "Browser: Working"]);
  expect(container.querySelector("article")?.querySelector('[aria-label="Unpin"]')).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Unpin"]')!.click());
  await cursor(7, "hidden");
  await cursor(8, "hidden");
  await cursor(9, "acting");
  expect(names()).toEqual(["Browser: Working"]);
});
