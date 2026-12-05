// @vitest-environment jsdom
// The Bots rail lists bots only (owner D3/D4 2026-12-04): no thread 'Now' strip, and each row says its state in words
// (accessible name and a visible label), never by the blue dot or the face's motion alone (WCAG 2.2 1.4.1, 2.3.3).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { UiStore } from "../ui-state/uiState.ts";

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
  vi.restoreAllMocks();
});

async function mountBots() {
  // demoWorld: Reviewer and Browser Hand need the person, CI Watch and Release Notes run, a worker of Reviewer runs.
  const host = new FakeHost(demoWorld());
  activeHost = host;
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  activeClient = client;
  const store = new UiStore({ mode: "bots", botId: "main", sidebarOpen: true }, null);
  await act(async () => {
    root!.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  await waitFor(() => container!.querySelector('[data-bot-row="ci"]'), "the bot rail rows");
  return { store };
}

describe("Bots rail: bots only, state in words", () => {
  it("shows no thread Now strip, even while threads need the person or run", async () => {
    await mountBots();
    expect(container!.querySelector('[data-bot-row="reviewer"]')).not.toBeNull();
    expect(container!.querySelector("[data-now-strip]")).toBeNull();
    expect(container!.querySelector("[data-now-item]")).toBeNull();
  });

  it("names each row's state in its accessible name and shows Working in text, not only by color or motion", async () => {
    await mountBots();
    const row = (id: string) => container!.querySelector<HTMLElement>(`[data-bot-row="${id}"]`)!;
    expect(row("reviewer").getAttribute("aria-label")).toBe("Reviewer, Needs you");
    expect(row("browser").getAttribute("aria-label")).toBe("Browser Hand, Needs you");
    expect(row("ci").getAttribute("aria-label")).toBe("CI Watch, Working");
    expect(row("scout").getAttribute("aria-label")).toBe("Scout");
    expect(row("ci").getAttribute("data-bot-state")).toBe("working");
    expect(row("ci").querySelector("[data-bot-status]")?.textContent).toBe("Working");
    expect(row("scout").querySelector("[data-bot-status]")).toBeNull();
  });
});
