// @vitest-environment jsdom
// P14-5 Gap 1: a route chunk that keeps failing (BotChat-*.js or ThreadMode-*.js answering 503) used to reload the page in a
// loop: the workspace's LazyRouteLoaded marker committed beside the route's placeholder and cleared the reload guard before
// the route's chunk failed. The real App renders the bots or threads route; the route module's import rejects as a browser's
// does, window.location.reload() is counted, and each reload is a new page load (fresh root, same sessionStorage).
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";

const chunk = vi.hoisted(() => ({ botChat: true, threadMode: true }));
const chunkError = (name: string) => new TypeError(`Failed to fetch dynamically imported module: http://localhost/assets/${name}-test.js`);
// The route chunks (app/workspaceRoutes.tsx) read the component off the imported module: while the flag is set that read
// rejects the route's load with the browser's chunk error, on every attempt.
vi.mock("./BotChat.tsx", async (importOriginal) => {
  const original = await importOriginal<typeof import("./BotChat.tsx")>();
  return { get BotChat() { if (chunk.botChat) throw chunkError("BotChat"); return original.BotChat; } };
});
vi.mock("../threads/ThreadMode.tsx", async (importOriginal) => {
  const original = await importOriginal<typeof import("../threads/ThreadMode.tsx")>();
  return { get ThreadMode() { if (chunk.threadMode) throw chunkError("ThreadMode"); return original.ThreadMode; } };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface Page { readonly root: Root; readonly container: HTMLDivElement; readonly host: FakeHost; readonly client: HostClient }
let page: Page | null = null;
let reloads = 0;

function closePage() {
  if (!page) return;
  const { root, container, host, client } = page;
  act(() => root.unmount());
  client.close();
  host.close();
  container.remove();
  page = null;
}

beforeEach(() => {
  sessionStorage.clear();
  chunk.botChat = true;
  chunk.threadMode = true;
  reloads = 0;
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
  // The boundary reloads through window.location.reload() (RootErrorBoundary handleReload): the stub keeps every URL field.
  const real = window.location;
  vi.stubGlobal("location", {
    href: real.href, origin: real.origin, protocol: real.protocol, host: real.host, hostname: real.hostname, port: real.port,
    pathname: real.pathname, search: real.search, hash: real.hash, ancestorOrigins: real.ancestorOrigins,
    assign: () => {}, replace: () => {}, toString: () => real.href,
    reload: () => { reloads++; },
  });
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  closePage();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

// The route error: the catalog text ("This view could not be loaded. ...") or, before the catalog loads, the boundary's own.
const failedText = /could not be loaded/;

/** One page load, as main.tsx mounts it (StrictMode); resolves once the page reloaded or settled on a screen. */
async function loadPage(ui: Partial<UiState>, settled: (container: HTMLDivElement) => boolean): Promise<"reloaded" | "settled"> {
  closePage();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const host = new FakeHost(demoWorld());
  let entries: OutboxEntry[] = [];
  const client = new HostClient(host, { outbox: { load: () => entries, save: (next) => { entries = next; } }, cache: null, demo: null });
  page = { root, container, host, client };
  const before = reloads;
  await act(async () => {
    root.render(
      <StrictMode>
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
          <App ui={new UiStore(ui, null)} scene={null} />
        </HostProvider>
      </StrictMode>,
    );
  });
  const deadline = Date.now() + 5_000;
  for (;;) {
    if (reloads > before) return "reloaded";
    if (settled(container)) return "settled";
    if (Date.now() > deadline) throw new Error("the page neither reloaded nor settled within 5 s");
    // discipline-allow: test-fixed-sleep poll interval of the bounded wait above (5 s deadline), not a fixed wait
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  }
}

/** Loads the page, and again after every reload, up to `limit` loads; returns how many loads ran. */
async function loadUntilSettled(ui: Partial<UiState>, settled: (container: HTMLDivElement) => boolean, limit = 6): Promise<number> {
  for (let load = 1; load <= limit; load++) {
    if ((await loadPage(ui, settled)) === "settled") return load;
  }
  return limit;
}

const showsFailure = (container: HTMLDivElement) => failedText.test(container.textContent ?? "");

describe("a route chunk that keeps failing", () => {
  it.each([
    ["bots", { mode: "bots", botId: "main" } satisfies Partial<UiState>],
    ["threads", { mode: "threads", threadId: null } satisfies Partial<UiState>],
  ] as const)("reloads the %s page once, then shows the route's error with Reload", { timeout: 30_000 }, async (_mode, ui) => {
    const loads = await loadUntilSettled(ui, showsFailure);
    expect(reloads).toBe(1);
    expect(loads).toBe(2);
    expect(showsFailure(page!.container)).toBe(true);
    expect([...page!.container.querySelectorAll("button")].some((button) => button.textContent === "Reload")).toBe(true);
    // Settled: nothing reloads it later either (a reload loop reloads within milliseconds of the failure).
    // discipline-allow: test-fixed-sleep observation window after the page settled; nothing the test waits for comes in it
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 200)); });
    expect(reloads).toBe(1);
  });

  it("takes a direct link to Apps on the hosted web to another page, where nothing of apps is offered", { timeout: 30_000 }, async () => {
    setHostedHttpSource(() => null);
    try {
      await loadUntilSettled({ mode: "apps", threadId: null }, showsFailure);
      expect(page!.container.querySelector("[data-goat-apps-mode], [data-rail-apps]")).toBeNull();
    } finally { setHostedHttpSource(null); }
  });

  it("recovers: with the chunk back, Reload renders the route and its guard clears", { timeout: 30_000 }, async () => {
    await loadUntilSettled({ mode: "bots", botId: "main" }, showsFailure);
    expect(Object.values({ ...sessionStorage })).toEqual(["surface:bot-chat"]);
    chunk.botChat = false;
    const reloadButton = [...page!.container.querySelectorAll("button")].find((button) => button.textContent === "Reload")!;
    act(() => reloadButton.click());
    expect(reloads).toBe(2);
    const guards = () => Object.keys({ ...sessionStorage }).filter((key) => key.startsWith("goat2:chunk-reload:"));
    // Settled once the bot chat rendered and, in the effect after that commit, its guard cleared.
    expect(await loadPage({ mode: "bots", botId: "main" }, (container) => container.querySelector("[data-bot-timeline]") !== null && guards().length === 0)).toBe("settled");
    expect(guards()).toEqual([]);
    expect(showsFailure(page!.container)).toBe(false);
  });
});
