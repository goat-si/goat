// @vitest-environment jsdom
// Settings > Providers > Add provider: every built-in provider the host can install offers Install and add, and a CLI
// installed outside GOAT (in a terminal) shows up when the catalog opens, when the window comes back, or on Check.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { Catalog } from "./Catalog.tsx";
import { performCatalogItem } from "./catalogActions.ts";
import { RECHECK_MIN_GAP_MS } from "./catalogRecheck.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { CatalogItem } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-11T00:00:00.000Z";
const MISSING = ["antigravity", "muse", "fx"];

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let now = 1_000_000;

// The checks are shared by every catalog on the page: each test starts one gap after the last one's check (which has
// ended by then).
beforeEach(() => {
  now += RECHECK_MIN_GAP_MS;
});

afterEach(() => {
  if (root) act(() => root!.unmount());
  host?.remove();
  root = null;
  host = null;
  vi.restoreAllMocks();
});

/** The demo board with Antigravity, Muse and fx not installed on this machine: their slots are off and known missing. */
function missingEntries(installed: ReadonlyArray<string> = []): ServerProviderEntry[] {
  return demoProviderEntries(AT).map((e) => {
    if (!MISSING.includes(e.instanceId)) return e;
    if (installed.includes(e.instanceId)) {
      const { message: _missing, ...probe } = e.probe;
      return { ...e, enabled: false, setup: { canAuthenticate: true, canInstall: true }, probe: { ...probe, installed: true, cli: "present", status: "ready", version: "1.0.0" } };
    }
    return { ...e, enabled: false, setup: { canAuthenticate: true, canInstall: true },
      probe: { ...e.probe, installed: false, cli: "missing", status: "error", version: null, models: [], message: "Not installed" } };
  });
}

function mount(call: (method: string, payload: unknown) => Promise<unknown>, entries: ServerProviderEntry[]) {
  const port = { subscribe: () => () => {}, onRefused: () => () => {}, watchState: () => () => {}, call } as unknown as HostProviderPort;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const render = (list: ServerProviderEntry[]) => act(() => {
    root!.render(<ProvidersProvider port={port}><Catalog entries={list} keptOff={[]} hidden={[]} onAdded={() => {}} /></ProvidersProvider>);
  });
  render(entries);
  return { container: host, render };
}

const row = (container: HTMLElement, key: string) => container.querySelector<HTMLElement>(`[data-catalog-item="${key}"]`)!;
const buttons = (el: HTMLElement) => Array.from(el.querySelectorAll("button")).map((b) => b.textContent);
const refreshes = (call: ReturnType<typeof vi.fn>) => call.mock.calls.filter(([m]) => m === "server.refreshProviders");
const flush = async () => { await act(async () => { await Promise.resolve(); await Promise.resolve(); }); };

describe("Add provider: install and find built-in CLIs", () => {
  it("offers Install and add for Antigravity, Muse and fx, and the click turns the slot on and starts the install", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const call = vi.fn(async () => ({}));
    const { container } = mount(call, missingEntries());
    for (const key of MISSING) {
      expect(buttons(row(container, key))).toContain("Install and add");
    }
    const install = Array.from(row(container, "antigravity").querySelectorAll("button")).find((b) => b.textContent === "Install and add")!;
    await act(async () => { install.click(); await Promise.resolve(); });
    await flush();
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "antigravity", enabled: true }));
    expect(call).toHaveBeenCalledWith("providerInstall.start", { instanceId: "antigravity" });
  });

  it("checks again when the catalog opens and when the window comes back, at most once per gap, and the installed CLI turns into Add", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const call = vi.fn(async () => ({}));
    const { container, render } = mount(call, missingEntries());
    await flush();
    expect(refreshes(call)).toEqual([["server.refreshProviders", {}]]);

    // Back to the window right away: no second check (debounced).
    await act(async () => { window.dispatchEvent(new Event("focus")); await Promise.resolve(); });
    expect(refreshes(call)).toHaveLength(1);

    // Back later (after installing agy in a terminal): one more check, also when both focus and visibility fire.
    now += RECHECK_MIN_GAP_MS;
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      document.dispatchEvent(new Event("visibilitychange"));
      await Promise.resolve();
    });
    expect(refreshes(call)).toHaveLength(2);

    // The host's new list: Antigravity is installed now, so it can simply be added.
    render(missingEntries(["antigravity"]));
    expect(buttons(row(container, "antigravity"))).toContain("Add");
    expect(buttons(row(container, "antigravity"))).not.toContain("Install and add");
  });

  it("shows Check on a row that is not installed; one check runs at a time", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    let finish: () => void = () => {};
    const call = vi.fn(async (method: string) => {
      if (method === "server.refreshProviders") await new Promise<void>((resolve) => { finish = resolve; });
      return {};
    });
    const { container } = mount(call, missingEntries());
    await flush();
    expect(refreshes(call)).toHaveLength(1);
    const check = () => Array.from(row(container, "fx").querySelectorAll("button")).find((b) => b.textContent === "Check" || b.textContent === "Checking…")!;
    expect(check().textContent).toBe("Checking…");
    expect(check().disabled).toBe(true);
    await act(async () => { finish(); await Promise.resolve(); });
    await flush();
    expect(check().textContent).toBe("Check");
    await act(async () => { check().click(); await Promise.resolve(); });
    // A manual check is not held back by the gap.
    expect(refreshes(call)).toHaveLength(2);
    await act(async () => { check().click(); await Promise.resolve(); });
    expect(refreshes(call)).toHaveLength(2);
    await act(async () => { finish(); await Promise.resolve(); });
  });


  it("keeps each machine's checks apart: one machine's running or recent check never holds back or shows on another's", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    let finishA: () => void = () => {};
    const callA = vi.fn(async (method: string) => {
      if (method === "server.refreshProviders") await new Promise<void>((resolve) => { finishA = resolve; });
      return {};
    });
    const callB = vi.fn(async () => ({}));
    const portOf = (call: (method: string, payload: unknown) => Promise<unknown>) =>
      ({ subscribe: () => () => {}, onRefused: () => () => {}, watchState: () => () => {}, call }) as unknown as HostProviderPort;
    const portA = portOf(callA), portB = portOf(callB);
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const catalogFor = (port: HostProviderPort, id: string, shown: boolean) => shown
      ? <div data-machine={id}><ProvidersProvider port={port}><Catalog entries={missingEntries()} keptOff={[]} hidden={[]} onAdded={() => {}} /></ProvidersProvider></div>
      : null;
    // Machine A's catalog opens and starts a check that keeps running.
    act(() => { root!.render(<>{catalogFor(portA, "a", true)}{catalogFor(portB, "b", false)}</>); });
    await flush();
    expect(refreshes(callA)).toHaveLength(1);
    // Machine B's catalog opens meanwhile (another window, same moment): B is checked too.
    act(() => { root!.render(<>{catalogFor(portA, "a", true)}{catalogFor(portB, "b", true)}</>); });
    await flush();
    expect(refreshes(callB)).toHaveLength(1);
    const checkOf = (id: string) => Array.from(host!.querySelectorAll(`[data-machine="${id}"] [data-catalog-item="fx"] button`)).find((x) => x.textContent === "Check" || x.textContent === "Checking…")!;
    expect(checkOf("b").textContent).toBe("Check");
    expect(checkOf("a").textContent).toBe("Checking…");
    await act(async () => { finishA(); await Promise.resolve(); });
    await flush();
    expect(checkOf("a").textContent).toBe("Check");
  });

  it("never checks on its own when every built-in provider is installed or added", async () => {
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const call = vi.fn(async () => ({}));
    const { container } = mount(call, missingEntries(MISSING));
    await flush();
    await act(async () => { now += RECHECK_MIN_GAP_MS; window.dispatchEvent(new Event("focus")); await Promise.resolve(); });
    expect(refreshes(call)).toHaveLength(0);
    expect(buttons(row(container, "fx"))).not.toContain("Check");
  });
});

describe("Add provider: copying an install command", () => {
  const PRESET = "preset:omp";
  const setClipboard = (value: unknown) => Object.defineProperty(navigator, "clipboard", { value, configurable: true });
  afterEach(() => { vi.useRealTimers(); setClipboard(undefined); });
  const open = () => mount(vi.fn(async () => ({})), missingEntries()).container;
  const copyButton = (container: HTMLElement) => Array.from(row(container, PRESET).querySelectorAll("button")).find((b) => b.textContent === "Copy install" || b.textContent === "Copied")!;
  const press = async (container: HTMLElement) => { await act(async () => { copyButton(container).click(); await Promise.resolve(); }); await flush(); };
  const failure = (container: HTMLElement) => row(container, PRESET).querySelector("[data-copy-failed]");

  it.each([
    ["there is no clipboard", undefined],
    ["the browser refuses", { writeText: () => Promise.reject(new Error("denied")) }],
  ])("shows the command to copy by hand when %s", async (_name, clipboard) => {
    setClipboard(clipboard);
    const container = open();
    await press(container);
    expect(copyButton(container).textContent).toBe("Copy install");
    expect(failure(container)?.querySelector('[role="alert"]')?.textContent).toBe("Could not copy. Select the text and copy it manually.");
    expect(failure(container)?.querySelector("code")?.textContent).toBeTruthy();
    // The next copy that works clears it, and copies what the row had shown.
    const command = failure(container)!.querySelector("code")!.textContent;
    const writeText = vi.fn(async () => {});
    setClipboard({ writeText });
    await press(container);
    expect(writeText).toHaveBeenCalledWith(command);
    expect(copyButton(container).textContent).toBe("Copied");
    expect(failure(container)).toBeNull();
  });

  it("says Copied for a moment and leaves no timer when it closes, also when the copy ends later", async () => {
    vi.useFakeTimers();
    setClipboard({ writeText: async () => {} });
    const container = open();
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    await press(container);
    expect(copyButton(container).textContent).toBe("Copied");
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
    expect(copyButton(container).textContent).toBe("Copy install");

    const idle = vi.getTimerCount();
    await press(container);
    expect(vi.getTimerCount()).toBe(idle + 1);
    let finish: () => void = () => {};
    setClipboard({ writeText: () => new Promise<void>((resolve) => { finish = resolve; }) });
    await press(container);
    act(() => root!.unmount());
    root = null;
    const closed = vi.getTimerCount();
    expect(closed).toBeLessThanOrEqual(idle);
    finish();
    await flush();
    expect(vi.getTimerCount()).toBe(closed);
  });

  it("keeps the newest copy's answer when an older one fails late", async () => {
    let failFirst: () => void = () => {};
    setClipboard({ writeText: () => new Promise<void>((_resolve, reject) => { failFirst = () => reject(new Error("late")); }) });
    const container = open();
    await press(container);
    setClipboard({ writeText: async () => {} });
    await press(container);
    await act(async () => { failFirst(); await Promise.resolve(); });
    await flush();
    expect(copyButton(container).textContent).toBe("Copied");
    expect(failure(container)).toBeNull();
  });

  it("performCatalogItem reports a copy that failed as failed", async () => {
    const item: CatalogItem = { key: "tool", name: "Tool", blurb: "", badge: "", added: false, section: "more", icon: { driver: "tool" }, cloud: false, installed: false,
      action: { kind: "copy", text: "install tool", docsUrl: "https://example.com" } };
    const onCopy = vi.fn();
    const perform = () => performCatalogItem(vi.fn() as never, [], item, vi.fn(), onCopy);
    setClipboard(undefined);
    expect(await perform()).toBe(false);
    setClipboard({ writeText: async () => {} });
    expect(await perform()).toBe(true);
    expect(onCopy.mock.calls).toEqual([["tool", false], ["tool", true]]);
  });
});
