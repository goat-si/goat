// Test harness for the W5 S5a bot home: the whole App over the demo FakeHost (seven bots; Reviewer and Browser Hand need
// the person, CI Watch and Release Notes run), with a memory outbox and a frozen clock. Used by BotSidebar.test.tsx and
// BotInspector.test.tsx; not product code.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { vi } from "vitest";
import { App } from "../App.tsx";
import { preloadWorkspaceRoute } from "../app/workspaceRoutes.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld, withBotFileLinks } from "../host/demoWorld.ts";
import { demoProviderEntries, FakeProviders } from "../host/fakeProviders.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

export const HARNESS_NOW = new Date("2026-12-03T12:05:00Z");

function memoryStorage() {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
}

export async function flush(ms: number) {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
}

export async function waitFor<T>(probe: () => T | null | undefined | false, milestone: string, timeoutMs = 5_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = probe();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out after ${timeoutMs} ms waiting for ${milestone}`);
    await flush(10);
  }
}

export async function click(el: Element | null, what: string) {
  if (!el) throw new Error("missing " + what);
  await act(async () => { (el as HTMLElement).click(); });
}

interface Mounted {
  readonly container: HTMLDivElement;
  readonly store: UiStore;
  readonly host: FakeHost;
  readonly client: HostClient;
}

let mounted: (Mounted & { readonly root: Root }) | null = null;

export function setUpDom() {
  // jsdom has no layout: the composer banner stack measures text ranges (v1 ComposerBannerStack isElementOverflowing).
  const range = Range.prototype as Range & { getBoundingClientRect?: () => DOMRect; getClientRects?: () => DOMRectList };
  if (typeof range.getBoundingClientRect !== "function") range.getBoundingClientRect = () => new DOMRect();
  if (typeof range.getClientRects !== "function") range.getClientRects = () => ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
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
}

export function tearDown() {
  if (mounted) {
    const m = mounted;
    act(() => m.root.unmount());
    m.client.close();
    m.host.close();
    m.container.remove();
    mounted = null;
  }
  document.body.innerHTML = "";
  vi.restoreAllMocks();
}

export async function mountBotHome(initial: Partial<UiState> = {}, beforeMount?: (client: HostClient) => void, hub?: { nodeId: string; name: string }): Promise<Mounted> {
  const world = hub ? withBotFileLinks(demoWorld(), hub) : demoWorld();
  const host = new FakeHost({ ...world, providers: new FakeProviders(demoProviderEntries(HARNESS_NOW.toISOString()), undefined, { now: () => HARNESS_NOW.toISOString(), stepMs: 2 }) });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  beforeMount?.(client);
  const store = new UiStore({ mode: "bots", botId: "reviewer", sidebarOpen: true, panelOpen: true, ...initial }, null);
  // As main.tsx: the route chunks the start state draws load before the first render.
  await preloadWorkspaceRoute(store.get());
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted = { container, store, host, client, root };
  await act(async () => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => HARNESS_NOW }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  await waitFor(() => container.querySelector('[data-bot-row="standup"], [data-tile="standup"]'), "the bot roster");
  return { container, store, host, client };
}
