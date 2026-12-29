// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame } from "./host/wire.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import {
  THEME_STORAGE_KEY,
  __resetThemeStoreForTests,
  getRenderedAppearance,
  getThemeMode,
  setTheme,
} from "./hooks/useTheme.ts";
import {
  deriveRailAccountIdentity,
  RailAccountMenu,
  type RailAccountMenuProps,
} from "./RailAccountMenu.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function installMatchMediaMock(initialMatches: boolean) {
  let matches = initialMatches;
  const listeners = new Set<(event: MediaQueryListEvent) => void>();
  const mql = {
    get matches() {
      return matches;
    },
    media: "(prefers-color-scheme: dark)",
    onchange: null,
    addEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.add(listener);
    },
    removeEventListener: (_type: string, listener: (event: MediaQueryListEvent) => void) => {
      listeners.delete(listener);
    },
    addListener: (listener: (event: MediaQueryListEvent) => void) => {
      listeners.add(listener);
    },
    removeListener: (listener: (event: MediaQueryListEvent) => void) => {
      listeners.delete(listener);
    },
    dispatchEvent: () => true,
  } as unknown as MediaQueryList;

  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => mql),
  });

  return {
    setMatches(next: boolean) {
      matches = next;
      const event = { matches: next, media: "(prefers-color-scheme: dark)" } as MediaQueryListEvent;
      for (const listener of [...listeners]) listener(event);
    },
  };
}

let cleanup: (() => void) | null = null;

function renderMenu(props: Partial<RailAccountMenuProps> = {}) {
  const onOpen = props.onOpen ?? vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const merged: RailAccountMenuProps = {
    active: false,
    build: "b4fa7e2 · goat2",
    platform: "MacIntel",
    onOpen,
    ...props,
  };
  act(() => {
    root.render(createElement(RailAccountMenu, merged));
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, onOpen };
}

async function openMenu(host: HTMLElement, ariaLabel = "Account and settings") {
  const trigger = host.querySelector<HTMLButtonElement>(`button[aria-label="${ariaLabel}"]`)!;
  await act(async () => {
    trigger.click();
    await Promise.resolve();
  });
  return trigger;
}

beforeEach(() => {
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  localStorage.clear();
  __resetThemeStoreForTests();
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  document.body.innerHTML = "";
});

describe("RailAccountMenu (compact 5-row popover)", () => {
  it("renders the compact identity header, Settings (with platform shortcut), Keyboard shortcuts, 3-way Theme picker, and clickable build row without dumping 14 settings pages", async () => {
    installMatchMediaMock(false);
    const onOpen = vi.fn();
    const { host } = renderMenu({ onOpen, active: true, build: "b4fa7e2 · goat2" });

    const trigger = await openMenu(host);
    expect(trigger.getAttribute("aria-current")).toBe("page");
    expect(trigger.getAttribute("data-active")).toBe("true");
    expect(trigger.getAttribute("aria-expanded")).toBe("true");

    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]');
    expect(popup).not.toBeNull();

    // 1. Non-interactive identity header defaults honestly to Local mode.
    const header = popup!.querySelector<HTMLElement>("[data-rail-account-header]");
    expect(header).not.toBeNull();
    expect(header!.getAttribute("role")).toBeNull();
    expect(header!.querySelector("[data-rail-account-name]")?.textContent).toBe("Local mode");
    expect(header!.querySelector("[data-rail-account-subtitle]")?.textContent).toBe(
      "Settings & preferences",
    );

    // 2. Compact menu structure: 4 menuitem actions (Account, Settings, Keyboard shortcuts, Build) + 3 menuitemradio theme controls; no 14-item Settings dump.
    const menuItems = popup!.querySelectorAll('[role="menuitem"]');
    const radioItems = popup!.querySelectorAll('[role="menuitemradio"]');
    expect(menuItems.length).toBe(4);
    expect(radioItems.length).toBe(3);
    expect(popup!.textContent).not.toContain("Providers");
    expect(popup!.textContent).not.toContain("Storage");
    expect(popup!.textContent).not.toContain("Developer");

    // 2b. Account item opens /settings/account.
    const accountItem = popup!.querySelector<HTMLElement>('[data-rail-account-action="account"]')!;
    expect(accountItem).not.toBeNull();
    expect(accountItem.textContent).toContain("Account");
    await act(async () => {
      accountItem.click();
    });
    expect(onOpen).toHaveBeenCalledWith("/settings/account");

    // Re-open to verify Settings item.
    await openMenu(host);
    const reopenedPopup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;

    // 3. Settings item shows macOS shortcut hint (aria-hidden so accessible name stays "Settings") and opens /settings/general by default.
    const settingsItem = reopenedPopup.querySelector<HTMLElement>('[data-rail-account-action="settings"]')!;
    expect(settingsItem.textContent).toContain("Settings");
    expect(settingsItem.getAttribute("aria-keyshortcuts")).toBe("Meta+,");
    const shortcutEl = settingsItem.querySelector('[data-slot="menu-shortcut"]');
    expect(shortcutEl?.textContent).toBe("⌘,");
    expect(shortcutEl?.getAttribute("aria-hidden")).toBe("true");
    await act(async () => {
      settingsItem.click();
    });
    expect(onOpen).toHaveBeenCalledWith("/settings/general");
  });

  it("uses Ctrl+, on non-macOS, omits data-active when inactive, honors last settingsPath, custom identity, and routes Keyboard shortcuts & build row to keybindings/about", async () => {
    installMatchMediaMock(false);
    const onOpen = vi.fn();
    const { host } = renderMenu({
      onOpen,
      active: false,
      platform: "Linux x86_64",
      settingsPath: "/settings/appearance",
      identity: { name: "Jun", subtitle: "pen-macbookair" },
      build: "Demo",
    });

    const trigger = await openMenu(host);
    // Avoid data-active="false" which would hit app.css [data-active="false"] !important hover override.
    expect(trigger.getAttribute("data-active")).toBeNull();
    expect(trigger.getAttribute("aria-current")).toBeNull();
    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;

    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("Jun");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("pen-macbookair");

    const settingsItem = popup.querySelector<HTMLElement>('[data-rail-account-action="settings"]')!;
    expect(settingsItem.getAttribute("aria-keyshortcuts")).toBe("Control+,");
    expect(settingsItem.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("Ctrl+,");
    await act(async () => {
      settingsItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(1, "/settings/appearance");

    // Re-open and click Keyboard shortcuts -> /settings/keybindings.
    await openMenu(host);
    const shortcutsItem = document.body.querySelector<HTMLElement>(
      '[data-rail-account-action="shortcuts"]',
    )!;
    expect(shortcutsItem.textContent).toContain("Keyboard shortcuts");
    await act(async () => {
      shortcutsItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(2, "/settings/keybindings");

    // Re-open and click build row -> /settings/about.
    await openMenu(host);
    const buildItem = document.body.querySelector<HTMLElement>("[data-rail-account-build]")!;
    expect(buildItem.textContent).toContain("Demo");
    expect(buildItem.getAttribute("aria-label")).toBe("About GOAT (Demo)");
    expect(buildItem.getAttribute("aria-disabled")).not.toBe("true");
    await act(async () => {
      buildItem.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(3, "/settings/about");
  });

  it("omits the build row when build is null and falls back to Local mode on blank identity name", async () => {
    installMatchMediaMock(false);
    const { host } = renderMenu({
      build: null,
      identity: { name: "   ", subtitle: "" },
    });

    await openMenu(host);
    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("Local mode");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toBe(
      "Settings & preferences",
    );
    expect(popup.querySelector("[data-rail-account-build]")).toBeNull();
    expect(popup.querySelectorAll('[role="menuitem"]').length).toBe(3);
  });

  it("switches System / Light / Dark live through useTheme(), syncs html.dark & localStorage, and stays reactive to external Appearance changes", async () => {
    const media = installMatchMediaMock(false);
    const { host } = renderMenu();

    await openMenu(host);
    const getRadio = (mode: "system" | "light" | "dark") =>
      document.body.querySelector<HTMLElement>(`[data-rail-account-theme="${mode}"]`)!;
    const getStatus = () =>
      document.body.querySelector<HTMLElement>("[data-rail-account-theme-status]")?.textContent;

    // Initial state: System (Light).
    expect(getRadio("system").getAttribute("aria-checked")).toBe("true");
    expect(getRadio("light").getAttribute("aria-checked")).toBe("false");
    expect(getRadio("dark").getAttribute("aria-checked")).toBe("false");
    expect(getStatus()).toBe("Auto (Light)");
    expect(document.documentElement.classList.contains("dark")).toBe(false);

    // Click Dark -> switches live, persists to goat2:theme, toggles html.dark, keeps popover open.
    await act(async () => {
      getRadio("dark").click();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).not.toBeNull();
    expect(getThemeMode()).toBe("dark");
    expect(getRenderedAppearance()).toBe("dark");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");
    expect(getRadio("dark").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Dark");

    // Click Light -> removes html.dark and updates storage.
    await act(async () => {
      getRadio("light").click();
    });
    expect(getThemeMode()).toBe("light");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getRadio("light").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Light");

    // Click System -> follows OS matchMedia changes live.
    await act(async () => {
      getRadio("system").click();
    });
    expect(getThemeMode()).toBe("system");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("system");
    expect(getRadio("system").getAttribute("aria-checked")).toBe("true");
    expect(getStatus()).toBe("Auto (Light)");

    await act(async () => {
      media.setMatches(true);
    });
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(getStatus()).toBe("Auto (Dark)");

    // External update (same store as AppearanceSettingsScreen) updates RailAccountMenu reactively.
    await act(async () => {
      setTheme("light");
    });
    expect(getRadio("light").getAttribute("aria-checked")).toBe("true");
    expect(getRadio("system").getAttribute("aria-checked")).toBe("false");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getStatus()).toBe("Light");
  });

  it("dismisses cleanly on Escape", async () => {
    installMatchMediaMock(false);
    const { host } = renderMenu();

    await openMenu(host);
    expect(document.body.querySelector('[data-slot="menu-popup"]')).not.toBeNull();

    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).toBeNull();
  });
});

function makeMockFleetMachine(
  name: string,
  state: FleetMachine["status"]["state"] = "online",
): FleetMachine {
  return {
    status: {
      machine: {
        nodeId: "node-local-1",
        name,
        hostUrl: "http://127.0.0.1:4193",
      },
      state,
      version: "0.2.0",
      lastSeenAt: "2026-12-01T12:00:00.000Z",
    },
    sample: null,
  } as unknown as FleetMachine;
}

class MockTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();

  constructor(initial: ConnectionState = "open") {
    this.state = initial;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }

  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }

  emitFrame(frame: HostFrame): void {
    for (const cb of [...this.frameCbs]) cb(frame);
  }

  close(): void {
    this.setState("closed");
  }
}

function renderMenuWithHost(
  transport: MockTransport,
  options: {
    readonly demo?: string | null;
    readonly props?: Partial<RailAccountMenuProps>;
  } = {},
) {
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: null,
    demo: options.demo ?? null,
  });
  const onOpen = options.props?.onOpen ?? vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const merged: RailAccountMenuProps = {
    active: false,
    build: "b4fa7e2 · goat2",
    platform: "MacIntel",
    onOpen,
    ...options.props,
  };
  act(() => {
    root.render(
      createElement(HostProvider, {
        value: {
          client,
          now: () => new Date("2026-12-01T12:00:00.000Z"),
          desktop: false,
          build: null,
        },
        children: createElement(RailAccountMenu, merged),
      }),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, client, onOpen };
}

describe("U-26: RailAccountMenu honest local account header", () => {
  it("deriveRailAccountIdentity resolves name priority and every honest connection/attention state", () => {
    const machine = makeMockFleetMachine("mac-studio", "online");
    expect(
      deriveRailAccountIdentity({ hostStatus: null, localMachine: null }),
    ).toEqual({
      name: "Local mode",
      subtitle: "Settings & preferences",
      connectionTone: null,
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: null,
      }),
    ).toEqual({
      name: "Local host",
      subtitle: "Connected",
      connectionTone: "connected",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: machine,
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "Connected",
      connectionTone: "connected",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: "demo" },
        localMachine: makeMockFleetMachine("This device", "online"),
      }),
    ).toEqual({
      name: "This device",
      subtitle: "Demo · Connected",
      connectionTone: "connected",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: makeMockFleetMachine("mac-studio", "blocked"),
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "Needs attention",
      connectionTone: "attention",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: makeMockFleetMachine("mac-studio", "update_needed"),
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "Connected · Update available",
      connectionTone: "attention",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "connecting", everConnected: false, demo: null },
        localMachine: null,
      }),
    ).toEqual({
      name: "Local host",
      subtitle: "Connecting…",
      connectionTone: "connecting",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "connecting", everConnected: true, demo: null },
        localMachine: machine,
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "Reconnecting…",
      connectionTone: "connecting",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "closed", everConnected: false, demo: null },
        localMachine: null,
      }),
    ).toEqual({
      name: "Local host",
      subtitle: "Offline",
      connectionTone: "offline",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "closed", everConnected: true, demo: null },
        localMachine: machine,
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "Disconnected",
      connectionTone: "offline",
    });
    expect(
      deriveRailAccountIdentity({
        identity: { name: "Jun", subtitle: "Custom host" },
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: machine,
      }),
    ).toEqual({
      name: "Jun",
      subtitle: "Custom host",
      connectionTone: null,
    });
    expect(
      deriveRailAccountIdentity({
        identity: { name: "Jun" },
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: machine,
      }),
    ).toEqual({
      name: "Jun",
      subtitle: "Connected",
      connectionTone: "connected",
    });
  });

  it("defers subscribe_fleet_summary until popover open, shows live local machine name & Connected state, avoids re-subscribing on theme clicks, and caches across close/reopen", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("open");
    const { host } = renderMenuWithHost(transport);

    // Closed at mount: must NOT emit subscribe_fleet or subscribe_fleet_summary at app boot.
    expect(transport.sent.filter((f) => f.type === "subscribe_fleet" || f.type === "subscribe_fleet_summary")).toHaveLength(0);

    // Open popover -> emits exactly one subscribe_fleet_summary (never full subscribe_fleet); shows Local host · Connected before snapshot arrives.
    await openMenu(host);
    expect(transport.sent.filter((f) => f.type === "subscribe_fleet")).toHaveLength(0);
    const fleetSubs = transport.sent.filter((f) => f.type === "subscribe_fleet_summary");
    expect(fleetSubs).toHaveLength(1);
    const subId = (fleetSubs[0] as Extract<ClientFrame, { type: "subscribe_fleet_summary" }>).subId;
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("Local host");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Connected");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("connected");

    // Host replies with fleet_summary -> updates live to real local machine name.
    await act(async () => {
      transport.emitFrame({
        type: "fleet_summary",
        subId,
        seq: 1,
        alertCount: 0,
        machines: [{ machine: { nodeId: "node-mac-studio", name: "mac-studio" }, state: "online" }],
      } as unknown as HostFrame);
    });
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("mac-studio");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Connected");

    // Interacting with Theme radio inside open menu must NOT churn subscribe_fleet_summary.
    await act(async () => {
      document.body.querySelector<HTMLElement>('[data-rail-account-theme="dark"]')!.click();
    });
    expect(transport.sent.filter((f) => f.type === "subscribe_fleet_summary")).toHaveLength(1);

    // Dismissing popover unsubscribes fleet summary; reopening renders cached "mac-studio" immediately.
    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(transport.sent.some((f) => f.type === "unsubscribe" && f.subId === subId)).toBe(true);

    await openMenu(host);
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("mac-studio");
  });

  it("does not re-render when repeated fleet summary frames carry an unchanged local machine", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    let renderCount = 0;
    function CountingMenu() {
      renderCount += 1;
      return createElement(RailAccountMenu, {
        active: false,
        build: "b4fa7e2 · goat2",
        platform: "MacIntel",
        onOpen: () => {},
      });
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: transport, now: () => new Date(), desktop: false, build: null },
          children: createElement(CountingMenu),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    await openMenu(host);
    const fleetSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_fleet_summary" }> => f.type === "subscribe_fleet_summary",
    )!;
    await act(async () => {
      transport.emitFrame({
        type: "fleet_summary",
        subId: fleetSub.subId,
        seq: 1,
        alertCount: 0,
        machines: [{ machine: { nodeId: "node-mac", name: "mac-studio" }, state: "online" }],
      } as unknown as HostFrame);
    });
    const afterInitial = renderCount;

    // Emit multiple fleet deltas for remote peers (rebuilding local machine object refs) with unchanged local name/state.
    await act(async () => {
      transport.emitFrame({
        type: "fleet_delta",
        subId: fleetSub.subId,
        seq: 2,
        updated: [
          { machine: { nodeId: "node-mac", name: "mac-studio" }, state: "online", running: 2 },
          { machine: { nodeId: "node-peer", name: "peer-1" }, state: "online", path: "direct", running: 1 },
        ],
      } as unknown as HostFrame);
      transport.emitFrame({
        type: "fleet_delta",
        subId: fleetSub.subId,
        seq: 3,
        updated: [{ machine: { nodeId: "node-mac", name: "mac-studio" }, state: "online", running: 3 }],
      } as unknown as HostFrame);
    });
    expect(renderCount).toBe(afterInitial);
  });

  it("reflects live connection transitions and fleet machine attention states, and respects explicit identity overrides", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("connecting");
    const { host } = renderMenuWithHost(transport);

    await openMenu(host);
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("Local host");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Connecting…");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("connecting");

    // Transition to open -> Connected, fleet summary subscribes and delivers blocked machine -> Needs attention.
    const flushFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    await act(async () => {
      transport.setState("open");
      await flushFrame();
    });
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Connected");
    const fleetSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_fleet_summary" }> => f.type === "subscribe_fleet_summary",
    );
    expect(fleetSub).toBeDefined();
    await act(async () => {
      transport.emitFrame({
        type: "fleet_summary",
        subId: fleetSub!.subId,
        seq: 1,
        alertCount: 0,
        machines: [{ machine: { nodeId: "node-pen-macbook", name: "pen-macbook" }, state: "blocked" }],
      } as unknown as HostFrame);
    });
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("pen-macbook");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Needs attention");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("attention");

    // Machine switches to update_needed -> Connected · Update available.
    await act(async () => {
      transport.emitFrame({
        type: "fleet_delta",
        subId: fleetSub!.subId,
        seq: 2,
        updated: [{ machine: { nodeId: "node-pen-macbook", name: "pen-macbook" }, state: "update_needed" }],
      } as unknown as HostFrame);
    });
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe(
      "Connected · Update available",
    );

    // Drop connection -> Disconnected, then reconnect attempt -> Reconnecting….
    await act(async () => {
      transport.setState("closed");
      await flushFrame();
    });
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Disconnected");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("offline");

    await act(async () => {
      transport.setState("connecting");
      await flushFrame();
    });
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Reconnecting…");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("connecting");
  });

  it("shows cold Offline state before ever connecting", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("closed");
    const { host } = renderMenuWithHost(transport);

    await openMenu(host);
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("Local host");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Offline");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("offline");
  });

  it("shows Demo · Connected in demo mode and allows explicit identity prop to override host values", async () => {
    installMatchMediaMock(false);
    const demoTransport = new MockTransport("open");
    const first = renderMenuWithHost(demoTransport, { demo: "demo" });
    await openMenu(first.host);
    const demoSub = demoTransport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_fleet_summary" }> => f.type === "subscribe_fleet_summary",
    )!;
    await act(async () => {
      demoTransport.emitFrame({
        type: "fleet_summary",
        subId: demoSub.subId,
        seq: 1,
        alertCount: 0,
        machines: [{ machine: { nodeId: "node-demo", name: "This device" }, state: "online" }],
      } as unknown as HostFrame);
    });
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("This device");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Demo · Connected");
    expect(
      document.body.querySelector("[data-rail-account-connection]")?.getAttribute("data-rail-account-connection"),
    ).toBe("connected");

    cleanup?.();
    cleanup = null;
    document.body.innerHTML = "";

    const overrideTransport = new MockTransport("open");
    const second = renderMenuWithHost(overrideTransport, {
      props: { identity: { name: "Owner Override", subtitle: "Custom status" } },
    });
    await openMenu(second.host);
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("Owner Override");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Custom status");
    expect(document.body.querySelector("[data-rail-account-connection]")).toBeNull();
  });

  it("uses semantic CSS token classes without raw Tailwind palette colors, border+shadow slop, raw hexes, or native title tooltip", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("open");
    const { host } = renderMenuWithHost(transport);

    const trigger = await openMenu(host);
    expect(trigger.getAttribute("title")).toBeNull();
    expect(trigger.className).toContain("focus-visible:ring-2");
    expect(trigger.className).toContain("focus-visible:ring-ring");

    const dot = document.body.querySelector<HTMLElement>("[data-rail-account-connection]")!;
    expect(dot.className).toContain("bg-[var(--goat2-status-ready)]");
    expect(dot.className).not.toContain("bg-emerald-500");
    expect(dot.className).not.toContain("bg-amber-500");
    expect(dot.className).not.toMatch(/#[0-9a-fA-F]{3,8}/);

    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    const radios = Array.from(popup.querySelectorAll<HTMLElement>('[role="menuitemradio"]'));
    expect(radios.length).toBe(3);
    for (const radio of radios) {
      expect(radio.className).not.toContain("shadow-xs");
      expect(radio.className).toContain("focus-visible:outline-none");
      expect(radio.className).toContain("focus-visible:ring-2");
      expect(radio.className).toContain("focus-visible:ring-ring");
      expect(radio.className).not.toMatch(/#[0-9a-fA-F]{3,8}/);
    }

    // Verify connecting / offline tones use semantic warning/idle tokens.
    const flushFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    await act(async () => {
      transport.setState("connecting");
      await flushFrame();
    });
    expect(
      document.body.querySelector<HTMLElement>("[data-rail-account-connection]")?.className,
    ).toContain("bg-[var(--goat2-status-warn)]");

    await act(async () => {
      transport.setState("closed");
      await flushFrame();
    });
    expect(
      document.body.querySelector<HTMLElement>("[data-rail-account-connection]")?.className,
    ).toContain("bg-[var(--goat2-status-idle)]");
  });

  it("closes on Escape and restores focus management cleanly", async () => {
    installMatchMediaMock(false);
    const { host } = renderMenu();

    const trigger = await openMenu(host);
    await act(async () => {
      trigger.focus();
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).not.toBeNull();

    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(document.body.querySelector('[data-slot="menu-popup"]')).toBeNull();
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(trigger);
  });

  it("localizes identity derivation, trigger aria-label, actions, theme picker, and about row in Korean and English", async () => {
    installMatchMediaMock(false);
    expect(
      deriveRailAccountIdentity({
        hostStatus: null,
        localMachine: null,
        locale: "ko",
      }),
    ).toEqual({
      name: "로컬 모드",
      subtitle: "환경설정",
      connectionTone: null,
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: null },
        localMachine: null,
        locale: "ko",
      }),
    ).toEqual({
      name: "로컬 호스트",
      subtitle: "연결됨",
      connectionTone: "connected",
    });
    expect(
      deriveRailAccountIdentity({
        hostStatus: { connection: "open", everConnected: true, demo: "demo" },
        localMachine: makeMockFleetMachine("mac-studio", "online"),
        locale: "ko",
      }),
    ).toEqual({
      name: "mac-studio",
      subtitle: "데모 · 연결됨",
      connectionTone: "connected",
    });

    setWebLocaleForTest("ko");
    const onOpen = vi.fn();
    const { host } = renderMenu({ onOpen, build: "b4fa7e2 · goat2" });

    const trigger = await openMenu(host, "계정 및 설정");
    expect(trigger.getAttribute("aria-label")).toBe("계정 및 설정");

    const popup = document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("로컬 모드");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("환경설정");
    expect(popup.querySelector('[data-rail-account-action="account"]')?.textContent).toContain("계정");
    expect(popup.querySelector('[data-rail-account-action="settings"]')?.textContent).toContain("설정");
    expect(popup.querySelector('[data-rail-account-action="shortcuts"]')?.textContent).toContain("단축키");
    expect(popup.querySelector("[data-rail-account-theme-status]")?.textContent).toBe("자동 (라이트)");
    expect(popup.querySelector('[data-rail-account-theme="system"]')?.textContent).toContain("시스템");
    expect(popup.querySelector('[data-rail-account-theme="light"]')?.textContent).toContain("라이트");
    expect(popup.querySelector('[data-rail-account-theme="dark"]')?.textContent).toContain("다크");
    expect(popup.querySelector("[data-rail-account-build]")?.getAttribute("aria-label")).toBe(
      "GOAT 정보 (b4fa7e2 · goat2)",
    );

    await act(async () => {
      popup.querySelector<HTMLElement>('[data-rail-account-action="account"]')!.click();
    });
    expect(onOpen).toHaveBeenCalledWith("/settings/account");
  });

  it("resolves non-zero-index local machine when remote peer is at index 0 and falls back to Local host on remote-only snapshots", async () => {
    installMatchMediaMock(false);
    const transport = new MockTransport("open");
    const { host } = renderMenuWithHost(transport);

    await openMenu(host);
    const fleetSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_fleet_summary" }> => f.type === "subscribe_fleet_summary",
    );
    expect(fleetSub).toBeDefined();

    const remoteSummary = {
      machine: { nodeId: "node-remote-0", name: "Remote Build Box" },
      state: "online",
      path: "direct",
      lastSeenAt: "2026-12-01T12:00:00.000Z",
      version: "0.2.0",
    };
    const localSummary = {
      machine: { nodeId: "node-local-1", name: "My Local Mac" },
      state: "online",
      path: null,
      lastSeenAt: null,
      version: "0.2.0",
    };

    // Index 0 is a remote peer, index 1 is the local machine -> must pick "My Local Mac".
    await act(async () => {
      if (fleetSub) {
        transport.emitFrame({
          type: "fleet_summary",
          subId: fleetSub.subId,
          seq: 1,
          alertCount: 0,
          machines: [remoteSummary, localSummary],
        } as unknown as HostFrame);
      }
    });
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("My Local Mac");

    // Delta removing local machine -> clears stale local name and falls back to "Local host".
    await act(async () => {
      if (fleetSub) {
        transport.emitFrame({
          type: "fleet_delta",
          subId: fleetSub.subId,
          seq: 2,
          removed: ["node-local-1"],
        } as unknown as HostFrame);
      }
    });
    expect(document.body.querySelector("[data-rail-account-name]")?.textContent).toBe("Local host");
    expect(document.body.querySelector("[data-rail-account-subtitle]")?.textContent).toBe("Connected");
  });
});
