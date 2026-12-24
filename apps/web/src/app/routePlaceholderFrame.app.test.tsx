// @vitest-environment jsdom
// A page whose chunk is on its way used to draw no sidebar, and the threads and Terminals placeholders no top bar either:
// when the chunk came the page moved 236 px to the right (and 40 px down). The placeholder now holds both places. The
// chunks here never arrive, so the real App stays on each route's placeholder.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { DEFAULT_UI, UiStore, type UiState } from "../ui-state/uiState.ts";

vi.mock("../threads/ThreadMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../terminals/TerminalsMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../inbox/InboxMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../pulls/PullsMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../usage/UsageMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../artifacts/ArtifactsMode.tsx", () => new Promise<never>(() => {}));
vi.mock("../settings/routines/RoutinesMode.tsx", () => new Promise<never>(() => {}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
beforeEach(() => {
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1440 });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({ matches: false, media: query, onchange: null, addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true }),
  });
});
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

it("keeps the top bar and the sidebar's column on every page that has a sidebar while its chunk loads", async () => {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const host = new FakeHost(demoWorld());
  let entries: OutboxEntry[] = [];
  const client = new HostClient(host, { outbox: { load: () => entries, save: (next) => { entries = next; } }, cache: null, demo: null });
  const store = new UiStore({ ...DEFAULT_UI, mode: "threads", sidebarOpen: true }, null);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.close(); container.remove(); });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  for (const mode of ["threads", "terminals", "inbox", "pulls", "usage", "artifacts", "routines"] as const) {
    await act(async () => { store.set({ mode }); });
    await vi.waitFor(() => expect(container.querySelector("[data-route-loading]"), mode).not.toBeNull());
    expect(container.querySelector("[data-topbar]"), mode).not.toBeNull();
    const column = container.querySelector("[data-route-sidebar-loading]");
    expect(column, mode).not.toBeNull();
    // Every page but the threads, whose frame draws its own column, stands in the workspace's resizable sidebar.
    expect(column!.closest("[data-resizable-sidebar]") !== null, mode).toBe(mode !== "threads");
    // It stands before the page, in the page's own frame.
    expect(column!.compareDocumentPosition(container.querySelector("[data-main-well]")!) & Node.DOCUMENT_POSITION_FOLLOWING, mode).toBeTruthy();
  }
});
