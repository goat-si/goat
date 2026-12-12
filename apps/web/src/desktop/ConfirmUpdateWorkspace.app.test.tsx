// @vitest-environment jsdom
// P1-04.3 item 3 (GOAT 1 #3992), light check P1: the desktop drops its awaiting-workspace install record only after the
// workspace screen really rendered. A screen that fails inside its error boundary must not confirm.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { resetConfirmUpdateWorkspaceForTests } from "./ConfirmUpdateWorkspace.tsx";

const failing = vi.hoisted(() => ({ rail: false }));
vi.mock("../shell/RailThreadsButton.tsx", async (importOriginal) => {
  const original = await importOriginal<typeof import("../shell/RailThreadsButton.tsx")>();
  return {
    ...original,
    RailThreadsButton: (props: Parameters<typeof original.RailThreadsButton>[0]) => {
      if (failing.rail) throw new Error("workspace screen failed to render");
      return original.RailThreadsButton(props);
    },
  };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function memoryStorage() {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
}

async function flush(ms: number) {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
}

async function waitFor<T>(probe: () => T | null | undefined | false, milestone: string, timeoutMs = 5_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out after ${timeoutMs} ms waiting for ${milestone}`);
    await flush(10);
  }
}

let container: HTMLDivElement | null = null;
let root: Root | null = null;
let activeClient: HostClient | null = null;
let activeHost: FakeHost | null = null;
const confirmUpdateWorkspace = vi.fn(async () => true);
const setNotificationBadge = vi.fn(async () => undefined);

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(() => preloadWorkspaceRoutes());

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState(null, "");
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1440 });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false, media: query, onchange: null,
      addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {},
      dispatchEvent: () => true,
    })),
  });
  (window as { goat2Desktop?: unknown }).goat2Desktop = { confirmUpdateWorkspace, setNotificationBadge };
  confirmUpdateWorkspace.mockClear();
  failing.rail = false;
  resetConfirmUpdateWorkspaceForTests();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  if (root) { act(() => root?.unmount()); root = null; }
  activeClient?.close();
  activeClient = null;
  activeHost?.close();
  activeHost = null;
  container?.remove();
  container = null;
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

async function mount(initial: Partial<UiState>) {
  const host = new FakeHost(demoWorld());
  activeHost = host;
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  activeClient = client;
  const store = new UiStore(initial, null);
  await act(async () => {
    root!.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
}

describe("ConfirmUpdateWorkspace in the App", () => {
  it("confirms once the workspace screen rendered", async () => {
    await mount({ mode: "bots", botId: "main", sidebarOpen: true });
    await waitFor(() => container!.querySelector('[data-bot-row="ci"]'), "the bot rail rows");
    expect(confirmUpdateWorkspace).toHaveBeenCalledTimes(1);
  });

  it("does not confirm when the workspace screen fails inside its error boundary", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    failing.rail = true;
    await mount({ mode: "bots", botId: "main", sidebarOpen: true });
    await flush(100);
    expect(container!.querySelector('[data-bot-row="ci"]')).toBeNull();
    expect(confirmUpdateWorkspace).not.toHaveBeenCalled();
  });
});
