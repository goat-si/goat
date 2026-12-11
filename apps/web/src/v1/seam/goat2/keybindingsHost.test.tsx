// @vitest-environment jsdom
// P6-K done-condition 3: Settings > Shortcuts saves to the host's keybindings file when the host keeps it, every
// window applies the host's keybindings_updated push, an older host keeps rules in this browser profile, and rules
// saved here before the host kept them move into the host file once.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { ClientFrame } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FAKE_KEYBINDINGS_PATH, FakeHost } from "../../../host/fakeHost.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { SETTINGS_KEYBINDINGS_PATH } from "../../../settings/SettingsMode.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { ShortcutsSettingsScreen } from "./ShortcutsSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import { connectKeybindingsHost } from "./keybindingsHostSync.ts";
import {
  KEYBINDINGS_STORAGE_KEY,
  KEYBINDINGS_HOST_MOVED_KEY,
  __resetKeybindingsForTests,
  getCustomKeybindingRules,
  getKeybindingsConfigPath,
  upsertKeybindingRuleHostBacked,
} from "./keybindingsStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: Array<() => void> = [];
let disposeClientSettings: Disposable | null = null;

async function flushUi(ticks = 6) {
  for (let i = 0; i < ticks; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_KEYBINDINGS_PATH, hash: "", search: {}, state: {} });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element.prototype.getAnimations !== "function") Element.prototype.getAnimations = () => [];
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn(() => ({
        matches: false, media: "", onchange: null,
        addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {},
        dispatchEvent: () => true,
      })),
    });
  }
});

afterEach(() => {
  for (const fn of cleanup.reverse()) fn();
  cleanup = [];
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  localStorage.clear();
  __resetKeybindingsForTests();
  document.body.innerHTML = "";
});

async function connect(options: {
  served?: boolean;
  file?: ReadonlyArray<{ command: string; key: string }>;
  refuseSave?: boolean;
  holdMove?: (release: () => void) => void;
} = {}) {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  if (options.served === false) fake.setKeybindingsServed(false);
  if (options.file !== undefined) fake.setKeybindingsFile(options.file);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  if (options.refuseSave === true) {
    // The host takes the frame but the answer is a refusal (for example a file it cannot overwrite).
    const send = client.saveKeybindings.bind(client);
    vi.spyOn(client, "saveKeybindings").mockImplementation(async (rules, opts, id) => {
      await send(rules, opts, id);
      fake.setKeybindingsFile(null);
      return { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "not_available", message: "keybindings not saved", retryable: false } };
    });
  }
  if (options.holdMove !== undefined) {
    // The move (an ifAbsent save) waits until the test releases it.
    const send = client.saveKeybindings.bind(client);
    const hold = options.holdMove;
    vi.spyOn(client, "saveKeybindings").mockImplementation(async (rules, opts, id) => {
      if (opts?.ifAbsent === true) await new Promise<void>((resolve) => hold(resolve));
      return send(rules, opts, id);
    });
  }
  await new Promise((resolve) => setTimeout(resolve, 25));
  const stop = connectKeybindingsHost(client);
  cleanup.push(stop);
  await flushUi();
  return { fake, client };
}

async function renderShortcutsScreen() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(V1I18n, null, createElement(ShortcutsSettingsScreen)));
  });
  cleanup.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  await flushUi();
  return container;
}

async function rebindSidebarToCtrlShiftL(container: HTMLElement) {
  const row = container.querySelector<HTMLElement>("#keybinding-sidebar\\.toggle")!;
  act(() => {
    row.querySelector<HTMLButtonElement>('button[aria-label^="Edit shortcut for"]')!.click();
  });
  await flushUi();
  act(() => {
    row.querySelector<HTMLInputElement>("input[data-keybinding-capture]")!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "l", code: "KeyL", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
    );
  });
  await flushUi();
  const save = [...row.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Save")!;
  act(() => {
    save.click();
  });
  await flushUi();
}

function keybindingFrames(fake: FakeHost): string[] {
  return fake.received
    .map((frame: ClientFrame) => frame.type)
    .filter((type) => type.startsWith("keybindings_"));
}

describe("Settings > Shortcuts on a host that keeps keybindings", () => {
  it("saves a rebind to the host file and shows where it lives", async () => {
    const { fake } = await connect();
    const container = await renderShortcutsScreen();
    expect(container.querySelector<HTMLButtonElement>('button[aria-label="Open keybindings.json"]')?.disabled).toBe(false);
    expect(getKeybindingsConfigPath()).toBe(FAKE_KEYBINDINGS_PATH);

    await rebindSidebarToCtrlShiftL(container);

    expect(fake.getKeybindings()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+l" }]);
    expect(keybindingFrames(fake)).toEqual(["keybindings_get", "keybindings_save"]);
    expect(container.querySelector("#keybinding-sidebar\\.toggle")?.textContent).toContain("Custom");
  });

  it("applies another window's save from the host push", async () => {
    const { fake } = await connect();
    const container = await renderShortcutsScreen();
    expect(container.querySelector("#keybinding-diff\\.toggle")?.textContent).not.toContain("Custom");

    await act(async () => {
      (fake as unknown as { emit(frame: unknown): void }).emit({
        type: "keybindings_updated",
        rules: [{ command: "diff.toggle", key: "mod+shift+y" }],
      });
    });
    await flushUi();

    expect(getCustomKeybindingRules()).toEqual([{ command: "diff.toggle", key: "mod+shift+y" }]);
    expect(container.querySelector("#keybinding-diff\\.toggle")?.textContent).toContain("Custom");
  });

  it("moves shortcuts saved in this browser before the host kept them into a host that has no file yet, once", async () => {
    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "sidebar.toggle", key: "mod+shift+l" }]));
    __resetKeybindingsForTestsKeepingStorage();
    const { fake } = await connect();
    expect(fake.getKeybindings()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+l" }]);
    expect(getCustomKeybindingRules()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+l" }]);
    expect(localStorage.getItem(KEYBINDINGS_HOST_MOVED_KEY)).toBe("1");
  });

  it("never brings back shortcuts someone cleared on the host: a stale profile takes the host's file", async () => {
    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "sidebar.toggle", key: "mod+shift+l" }]));
    __resetKeybindingsForTestsKeepingStorage();
    const { fake } = await connect({ file: [] });
    expect(fake.getKeybindings()).toEqual([]);
    expect(getCustomKeybindingRules()).toEqual([]);
  });

  it("keeps this browser's shortcuts and tries again later when the host does not answer the move", async () => {
    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "sidebar.toggle", key: "mod+shift+l" }]));
    __resetKeybindingsForTestsKeepingStorage();
    const { fake } = await connect({ refuseSave: true });
    expect(keybindingFrames(fake)).toEqual(["keybindings_save"]);
    expect(getCustomKeybindingRules()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+l" }]);
    expect(localStorage.getItem(KEYBINDINGS_HOST_MOVED_KEY)).toBeNull();
  });

  it("sends an edit made while the move was still waiting for the host, instead of replacing it with the host file", async () => {
    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "sidebar.toggle", key: "mod+shift+l" }]));
    __resetKeybindingsForTestsKeepingStorage();
    let release: () => void = () => {};
    const { fake } = await connect({ holdMove: (go) => { release = go; } });
    // The person edits while the host has not answered the move yet.
    await act(async () => {
      await upsertKeybindingRuleHostBacked({ command: "diff.toggle", key: "mod+shift+y" });
    });
    await act(async () => { release(); });
    await flushUi(12);
    // The host now holds what this profile holds: the moved rule and the edit (an override keeps the command's
    // other default binding, as GOAT 1's upsert does).
    expect(fake.getKeybindings()).toEqual(getCustomKeybindingRules());
    expect(fake.getKeybindings()).toEqual(expect.arrayContaining([
      { command: "sidebar.toggle", key: "mod+shift+l" },
      { command: "diff.toggle", key: "mod+shift+y" },
    ]));
  });

  it("sends an edit made while the connection was down when it comes back", async () => {
    const { fake } = await connect();
    await act(async () => { fake.drop(); });
    await flushUi();
    await act(async () => {
      await upsertKeybindingRuleHostBacked({ command: "diff.toggle", key: "mod+shift+y" });
    });
    await act(async () => { fake.reconnect(); });
    await flushUi(12);
    expect(fake.getKeybindings()).toEqual(getCustomKeybindingRules());
    expect(fake.getKeybindings()).toEqual(expect.arrayContaining([{ command: "diff.toggle", key: "mod+shift+y" }]));
  });

  it("after a refused move, an edit is sent on the next connection even though the host file exists by then", async () => {
    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "sidebar.toggle", key: "mod+shift+l" }]));
    __resetKeybindingsForTestsKeepingStorage();
    const { fake, client } = await connect({ refuseSave: true });
    await act(async () => {
      await upsertKeybindingRuleHostBacked({ command: "diff.toggle", key: "mod+shift+y" });
    });
    vi.mocked(client.saveKeybindings).mockRestore();
    fake.setKeybindingsFile([{ command: "chat.new", key: "mod+shift+n" }]);
    await act(async () => { fake.drop(); });
    await flushUi();
    await act(async () => { fake.reconnect(); });
    await flushUi(12);
    // The host now holds what this profile holds: the moved rule and the edit (an override keeps the command's
    // other default binding, as GOAT 1's upsert does).
    expect(fake.getKeybindings()).toEqual(getCustomKeybindingRules());
    expect(fake.getKeybindings()).toEqual(expect.arrayContaining([
      { command: "sidebar.toggle", key: "mod+shift+l" },
      { command: "diff.toggle", key: "mod+shift+y" },
    ]));
  });

  it("reads the host file once per connection: a repeated host status does not read it again, a reconnect does", async () => {
    const { fake } = await connect();
    expect(keybindingFrames(fake)).toEqual(["keybindings_get"]);

    // host_status repeats whenever pressure or admission changes.
    await act(async () => {
      fake.setDiskUsageSceneLevel("elevated");
      fake.setDiskUsageSceneLevel("ok");
    });
    await flushUi();
    expect(keybindingFrames(fake)).toEqual(["keybindings_get"]);

    // Another window saved while this one was offline: the reconnect reads the file again.
    await act(async () => {
      fake.drop();
    });
    await flushUi();
    await act(async () => {
      (fake as unknown as { keybindings: unknown[] }).keybindings = [{ command: "diff.toggle", key: "mod+shift+y" }];
      fake.reconnect();
    });
    await flushUi(12);
    expect(keybindingFrames(fake).filter((type) => type === "keybindings_get").length).toBeGreaterThanOrEqual(2);
    expect(getCustomKeybindingRules()).toEqual([{ command: "diff.toggle", key: "mod+shift+y" }]);
  });
});

describe("Settings > Shortcuts on a host that does not keep keybindings", () => {
  it("keeps the rebind in this browser and sends the host nothing about keybindings", async () => {
    const { fake } = await connect({ served: false });
    const container = await renderShortcutsScreen();
    expect(container.querySelector<HTMLButtonElement>('button[aria-label="Open keybindings.json"]')?.disabled).toBe(true);

    await rebindSidebarToCtrlShiftL(container);

    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toContain("mod+shift+l");
    expect(keybindingFrames(fake)).toEqual([]);
    expect(fake.getKeybindings()).toEqual([]);
  });
});

// The store module reads storage lazily; reset its memory but keep what the test put in storage.
function __resetKeybindingsForTestsKeepingStorage() {
  const saved = localStorage.getItem(KEYBINDINGS_STORAGE_KEY);
  __resetKeybindingsForTests();
  if (saved !== null) localStorage.setItem(KEYBINDINGS_STORAGE_KEY, saved);
  window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_STORAGE_KEY }));
}

