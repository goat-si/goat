// @vitest-environment jsdom
// Settings > Providers reorder (goat-si/goat#4257): the list follows the host setting providerOrder, a row's reorder
// grip moves it with the Up and Down arrow keys, the new order is saved on the host and announced, a provider the
// order does not name comes last, and a refused save puts the rows back.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProvidersMode } from "./ProvidersMode.tsx";
import type { ServerProviderEntry } from "./wire.ts";

vi.mock("../surfaces.ts", () => ({ confirmDialog: async () => true }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-11-30T11:55:00.000Z";
const BUILT_IN = ["codex", "codex-2", "claudeAgent", "cursor", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"];
/** The rows for an order of accounts: Codex has two, and one row. */
const rowsOf = (order: readonly string[]) => order.filter((id) => id !== "codex-2");

let root: Root | null = null;
let host: HTMLDivElement | null = null;
afterEach(() => {
  if (root) {
    const r = root;
    act(() => r.unmount());
  }
  host?.remove();
  root = null;
  host = null;
});

function makePort(initial: ServerProviderEntry[]) {
  let entries = initial;
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listeners.add(listener);
      listener(entries);
      return () => listeners.delete(listener);
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn(async () => ({})),
  } as unknown as HostProviderPort;
  const emit = (next: ServerProviderEntry[]) => {
    entries = next;
    act(() => {
      for (const listener of listeners) listener(entries);
    });
  };
  return { port, emit };
}

function mountProviders(options: { order?: string[] | null; connection?: "open" | "connecting"; save?: (patch: Record<string, unknown>) => Promise<{ ok: boolean; error?: { message: string } }> } = {}) {
  const { port, emit } = makePort(demoProviderEntries(AT));
  let settingsListener: ((settings: HostSettings | null) => void) | null = null;
  let settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: options.order ?? [] };
  // null: a host build from before the setting, whose settings frame has no providerOrder.
  if (options.order === null) delete (settings as { providerOrder?: string[] }).providerOrder;
  const updateSettings = vi.fn(options.save ?? (async () => ({ ok: true })));
  const client = {
    setDocumentHidden: () => {},
    getSnapshot: () => ({ connection: options.connection ?? "open" }),
    subscribe: () => () => {},
    watchSettings: (cb: (s: HostSettings | null) => void) => {
      settingsListener = cb;
      cb(settings);
      return () => {
        settingsListener = null;
      };
    },
    updateSettings,
  };
  const hostValue = { client, now: () => new Date(AT) } as unknown as HostContextValue;
  function Harness() {
    const [ui, setUiState] = useState<UiState>({ ...DEFAULT_UI, mode: "settings" });
    const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) =>
      setUiState((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }));
    return (
      <HostProvider value={hostValue}>
        <ProvidersProvider port={port}>
          <ProvidersMode ui={ui} setUi={setUi} top={null} rail={null} nav={null} />
        </ProvidersProvider>
      </HostProvider>
    );
  }
  host = document.createElement("div");
  document.body.appendChild(host);
  const r = createRoot(host);
  root = r;
  act(() => r.render(<Harness />));
  const pushSettings = (next: Partial<HostSettings>) => {
    settings = { ...settings, ...next };
    act(() => settingsListener?.(settings));
  };
  return { container: host, updateSettings, pushSettings, emit };
}

const rowIds = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-providers-list] [data-provider-row]")].map((row) => row.dataset.providerRow);
const grip = (container: HTMLElement, id: string) => container.querySelector<HTMLButtonElement>(`[data-provider-grip="${id}"]`);
const press = (target: HTMLElement, key: string) =>
  act(() => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });

describe("Settings > Providers order", () => {
  it("moves a provider with the arrow keys on its reorder grip, saves the order on the host and announces it", async () => {
    const { container, updateSettings, pushSettings } = mountProviders();
    expect(rowIds(container)).toEqual(rowsOf(BUILT_IN));
    const omo = grip(container, "omo");
    expect(omo).not.toBeNull();
    expect(omo?.getAttribute("aria-keyshortcuts")).toBe("ArrowUp ArrowDown");
    act(() => omo?.focus());
    await act(async () => {
      omo?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    const moved = ["codex", "codex-2", "claudeAgent", "cursor", "opencode", "antigravity", "omo", "pi", "acp-kimi-code", "acp-kilo"];
    expect(rowIds(container)).toEqual(rowsOf(moved));
    expect(updateSettings).toHaveBeenCalledWith({ providerOrder: moved });
    expect(container.querySelector("[data-providers-order-status]")?.textContent).toBe("OmO moved to position 6 of 9.");
    expect(document.activeElement).toBe(grip(container, "omo"));
    // The host's frame carries the saved order: the rows stay put.
    pushSettings({ providerOrder: moved });
    expect(rowIds(container)).toEqual(rowsOf(moved));
    // Down from the last row does nothing; Down moves it back.
    const kilo = grip(container, "acp-kilo")!;
    press(kilo, "ArrowDown");
    expect(updateSettings).toHaveBeenCalledTimes(1);
    await act(async () => {
      grip(container, "omo")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(rowIds(container)).toEqual(rowsOf(BUILT_IN));
  });

  it("lists providers in the saved order, a new provider last and a removed one gone", () => {
    const saved = ["omo", "pi", "codex", "codex-2", "claudeAgent", "cursor", "opencode", "antigravity", "acp-kimi-code", "acp-kilo"];
    const { container, emit } = mountProviders({ order: saved });
    expect(rowIds(container)).toEqual(rowsOf(saved));
    const entries = demoProviderEntries(AT);
    emit(entries.filter((e) => e.instanceId !== "pi").map((e) => (e.instanceId === "grok" ? { ...e, enabled: true } : e)));
    expect(rowIds(container)).toEqual(["omo", "codex", "claudeAgent", "cursor", "opencode", "antigravity", "acp-kimi-code", "acp-kilo", "grok"]);
  });

  it("puts the rows back and says so when the host refuses the new order", async () => {
    const { container, updateSettings } = mountProviders({ save: async () => ({ ok: false, error: { message: "The host is busy." } }) });
    await act(async () => {
      grip(container, "claudeAgent")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(updateSettings).toHaveBeenCalledTimes(1);
    expect(rowIds(container)).toEqual(rowsOf(BUILT_IN));
    expect(container.querySelector("[data-providers-order-error]")?.textContent).toContain("The host is busy.");
  });

  it("offers no reorder grip while the list is filtered by a search", () => {
    const { container } = mountProviders();
    const input = container.querySelector<HTMLInputElement>('[data-providers-sidebar] input')!;
    act(() => {
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set?.call(input, "co");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelectorAll("[data-provider-grip]").length).toBe(0);
  });

  it("keeps the newest of two quick moves on screen when the host echoes the first one", async () => {
    const { container, updateSettings, pushSettings } = mountProviders();
    await act(async () => {
      grip(container, "omo")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    await act(async () => {
      grip(container, "omo")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    const first = ["codex", "codex-2", "claudeAgent", "cursor", "opencode", "antigravity", "omo", "pi", "acp-kimi-code", "acp-kilo"];
    const second = ["codex", "codex-2", "claudeAgent", "cursor", "opencode", "omo", "antigravity", "pi", "acp-kimi-code", "acp-kilo"];
    expect(updateSettings).toHaveBeenNthCalledWith(1, { providerOrder: first });
    expect(updateSettings).toHaveBeenNthCalledWith(2, { providerOrder: second });
    pushSettings({ providerOrder: first });
    expect(rowIds(container)).toEqual(rowsOf(second));
    pushSettings({ providerOrder: second });
    expect(rowIds(container)).toEqual(rowsOf(second));
    // Another window puts the built-in order back: it wins.
    pushSettings({ providerOrder: BUILT_IN });
    expect(rowIds(container)).toEqual(rowsOf(BUILT_IN));
  });

  it("shows no error for an older move refused after a newer move was saved", async () => {
    let refuseFirst: ((value: { ok: boolean; error?: { message: string } }) => void) | null = null;
    let call = 0;
    const { container, updateSettings } = mountProviders({
      save: () => {
        call += 1;
        if (call === 1) return new Promise((resolve) => (refuseFirst = resolve));
        return Promise.resolve({ ok: true });
      },
    });
    await act(async () => {
      grip(container, "omo")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    await act(async () => {
      grip(container, "omo")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    expect(updateSettings).toHaveBeenCalledTimes(2);
    await act(async () => {
      refuseFirst?.({ ok: false, error: { message: "The host is busy." } });
    });
    expect(container.querySelector("[data-providers-order-error]")).toBeNull();
    expect(rowIds(container)).toEqual(["codex", "claudeAgent", "cursor", "opencode", "omo", "antigravity", "pi", "acp-kimi-code", "acp-kilo"]);
  });

  it("offers no reorder grip on a host without the setting or while this machine is disconnected", () => {
    const old = mountProviders({ order: null });
    expect(rowIds(old.container)).toEqual(rowsOf(BUILT_IN));
    expect(old.container.querySelectorAll("[data-provider-grip]").length).toBe(0);
    act(() => root?.unmount());
    root = null;
    host?.remove();
    const offline = mountProviders({ connection: "connecting" });
    expect(offline.container.querySelectorAll("[data-provider-grip]").length).toBe(0);
  });
});
