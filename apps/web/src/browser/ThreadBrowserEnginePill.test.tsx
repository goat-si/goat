// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { EngineChoice } from "@goat2/contracts-rs";

import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { LogLine } from "../host/wire.ts";
import { latestThreadBrowserEngine, ThreadBrowserEnginePill } from "./ThreadBrowserEnginePill.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => {
  act(() => root.render(null));
  container.remove();
});

const ASIDE_CHOICE: EngineChoice = {
  device: "mac-studio",
  engine: "aside",
  reason: "Aside is the first ready engine in the order Aside, Ego, GOAT browser",
  attempts: [{ engine: "aside", ok: true }],
};
const FALLBACK_CHOICE: EngineChoice = {
  device: "mac-studio",
  engine: "builtin",
  reason: "No engine before GOAT browser was ready, so this tab opened there (see attempts); this thread used Aside before",
  attempts: [
    { engine: "aside", ok: false, reason: "not signed in: Sign in to Aside" },
    { engine: "ego", ok: false, reason: "GOAT cannot drive this engine on this host yet" },
    { engine: "builtin", ok: true },
  ],
};

let seq = 0;
function cell(id: string, body: { engine?: string; engineChoice?: EngineChoice }): LogLine {
  seq += 1;
  return {
    seq,
    at: "2026-12-09T00:00:00Z",
    type: "item.completed",
    runId: "run-1",
    engineLocator: null,
    item: {
      id,
      threadId: "thr_a",
      runId: "run-1",
      ordinal: 0,
      status: "completed",
      updatedAt: "2026-12-09T00:00:00Z",
      type: "screen_cell",
      cellStatus: "completed",
      action: "open",
      durationMs: 10,
      images: [],
      ...body,
    },
  } as unknown as LogLine;
}

function message(id: string): LogLine {
  seq += 1;
  return {
    seq,
    at: "2026-12-09T00:00:00Z",
    type: "item.completed",
    runId: "run-1",
    engineLocator: null,
    item: { id, threadId: "thr_a", runId: "run-1", ordinal: 0, status: "completed", updatedAt: "2026-12-09T00:00:00Z", type: "assistant_message", messageId: id, text: "hi", streaming: false },
  } as unknown as LogLine;
}

function fakeClient(initial: ReadonlyArray<LogLine>) {
  const listeners = new Set<() => void>();
  let snapshot = { state: { threads: { thr_a: { lines: initial } } } };
  const client = {
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => snapshot,
    setDocumentHidden: () => undefined,
  } as unknown as HostClient;
  const publish = (lines: ReadonlyArray<LogLine>) => {
    snapshot = { state: { threads: { thr_a: { lines } } } };
    for (const listener of listeners) listener();
  };
  return { client, publish };
}

function mount(client: HostClient, threadId: string | null, isRemote = false) {
  return act(async () =>
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <ThreadBrowserEnginePill threadId={threadId} device="mac-studio" isRemote={isRemote} />
      </HostProvider>,
    ),
  );
}

it("reads the latest screen cell that used a browser, with its recorded choice", () => {
  const lines = [
    cell("c1", { engine: "aside", engineChoice: ASIDE_CHOICE }),
    message("m1"),
    cell("c2", { engine: "builtin", engineChoice: FALLBACK_CHOICE }),
    cell("c3", {}),
    message("m2"),
  ];
  const latest = latestThreadBrowserEngine(lines);
  expect(latest).toEqual({ engine: "builtin", choice: FALLBACK_CHOICE });
  // Cached per snapshot, so a store read returns the same object.
  expect(latestThreadBrowserEngine(lines)).toBe(latest);
  // A row from an older host has the engine without the choice.
  expect(latestThreadBrowserEngine([cell("c4", { engine: "aside" })])).toEqual({ engine: "aside", choice: null });
  expect(latestThreadBrowserEngine([message("m3"), cell("c5", {})])).toBeNull();
});

it("binds the pill to the engine the host reported and follows new cells live", async () => {
  document.body.append(container);
  const { client, publish } = fakeClient([cell("c1", { engine: "aside", engineChoice: ASIDE_CHOICE })]);
  await mount(client, "thr_a");
  const aside = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="aside"]');
  expect(aside?.getAttribute("aria-label")).toBe("Aside · mac-studio");
  await act(async () => aside?.click());
  expect(document.querySelector("[data-browser-engine-popover]")?.textContent).toContain(ASIDE_CHOICE.reason);
  await act(async () => aside?.click());

  const chromeChoice: EngineChoice = { device: "mac-studio", engine: "chrome", reason: "Chrome profile selected", attempts: [{ engine: "chrome", ok: true }] };
  await act(async () => publish([cell("c1b", { engine: "chrome", engineChoice: chromeChoice })]));
  const chrome = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="chrome"]');
  expect(chrome?.getAttribute("aria-label")).toBe("Chrome · mac-studio");
  expect(chrome?.querySelectorAll("circle").length).toBe(2);

  // A later cell fell back to GOAT browser: the local toolbar pill stays to show why.
  await act(async () => publish([cell("c1", { engine: "aside", engineChoice: ASIDE_CHOICE }), cell("c2", { engine: "builtin", engineChoice: FALLBACK_CHOICE })]));
  const fallback = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="builtin"]');
  expect(fallback).not.toBeNull();
  await act(async () => fallback?.click());
  expect(document.querySelector("[data-browser-engine-popover]")?.textContent).toContain("Aside · not signed in");

  // A cell that chose GOAT browser with nothing skipped: the local toolbar pill hides again.
  const plain: EngineChoice = { device: "mac-studio", engine: "builtin", reason: "GOAT browser serves agent tabs", attempts: [{ engine: "builtin", ok: true }] };
  await act(async () => publish([cell("c3", { engine: "builtin", engineChoice: plain })]));
  expect(container.querySelector("[data-browser-engine-pill]")).toBeNull();
});

it("shows the fallback reason and every attempt on a remote machine's pill", async () => {
  document.body.append(container);
  const { client } = fakeClient([cell("c2", { engine: "builtin", engineChoice: FALLBACK_CHOICE })]);
  await mount(client, "thr_a", true);
  const pill = container.querySelector<HTMLButtonElement>('[data-browser-engine-pill="builtin"]');
  expect(pill).not.toBeNull();
  await act(async () => pill?.click());
  const popover = document.querySelector("[data-browser-engine-popover]")?.textContent ?? "";
  expect(popover).toContain("this thread used Aside before");
  expect(popover).toContain("Aside · not signed in: Sign in to Aside");
  expect(popover).toContain("Ego · GOAT cannot drive this engine on this host yet");
});

it("shows GOAT browser when the host has reported no browser cell", async () => {
  document.body.append(container);
  const { client } = fakeClient([message("m1")]);
  await mount(client, "thr_a");
  expect(container.innerHTML).toBe("");
  await mount(client, null, true);
  expect(container.querySelector('[data-browser-engine-pill="builtin"]')).not.toBeNull();
});

