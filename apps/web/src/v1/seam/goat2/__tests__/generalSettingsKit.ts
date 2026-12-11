// Shared setup for the General settings suites (generalSettings*.test.tsx): hooks that reset storage and caches,
// a controllable transport, and mount helpers for GeneralSettingsScreen and useHostGeneralSettings.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, vi } from "vitest";
import { RegistryContext } from "@effect/atom-react";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { __resetFavoritesCacheForTests } from "../../../../providers/favorites.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { appAtomRegistry } from "../../../rpc/atomRegistry";
import { __setClientSettingsForTests } from "../../hooks/useSettings";
import { useHostGeneralSettings, type HostGeneralSettingsState } from "../generalSettingsHost";
import { __resetSnoozeSettingsCacheForTests, __liveSnoozeHostForTests } from "../generalSnoozePrefs";
import { GeneralSettingsScreen } from "../GeneralSettingsScreen";
import { V1I18n } from "../i18n";
import { setGoat2Location } from "../../npm/tanstack-react-router";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
/** Replaces what the next unmountMounted() (or afterEach) tears down. */
export function setMountedCleanup(next: () => void) {
  cleanup = next;
}
/** Unmounts the last mounted tree now. */
export function unmountMounted() {
  cleanup?.();
  cleanup = null;
}
let disposeClientSettings: Disposable | null = null;

/** Registers the shared beforeEach/afterEach of the General settings suites (storage, caches, jsdom shims). */
export function installGeneralSettingsTestHooks() {
  beforeEach(() => {
    localStorage.clear();
    __resetFavoritesCacheForTests();
    __resetSnoozeSettingsCacheForTests();
      __liveSnoozeHostForTests();
    disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
    setGoat2Location({ pathname: "/settings/general", hash: "", search: {}, state: {} });
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", {
        writable: true,
        value: () => ({
          matches: false,
          media: "",
          onchange: null,
          addListener: () => {},
          removeListener: () => {},
          addEventListener: () => {},
          removeEventListener: () => {},
          dispatchEvent: () => false,
        }),
      });
    }
    if (typeof globalThis.ResizeObserver === "undefined") {
      globalThis.ResizeObserver = class {
        observe() {}
        unobserve() {}
        disconnect() {}
      };
    }
  });

  afterEach(() => {
    vi.restoreAllMocks();
    cleanup?.();
    cleanup = null;
    setWebLocaleForTest(null);
    disposeClientSettings?.[Symbol.dispose]();
    disposeClientSettings = null;
    localStorage.clear();
    __resetFavoritesCacheForTests();
    __resetSnoozeSettingsCacheForTests();
      __liveSnoozeHostForTests();
    document.body.innerHTML = "";
  });
}

export async function flushMacrotasks(ms = 15) {
  await act(async () => {
    // discipline-allow: test-fixed-sleep moved from generalSettings.test.tsx: flushes React macrotasks, no child process or deadline
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

export async function createConnectedHost() {
  const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "general-settings" });
  // discipline-allow: test-fixed-sleep moved from generalSettings.test.tsx: flushes React macrotasks, no child process or deadline
  await new Promise((resolve) => setTimeout(resolve, 10));
  return { fake, client };
}

/** Deterministic controllable transport for testing exact loading, disconnect, refusal, and overlapping-save timing. */
export class ManualTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private frameCbs = new Set<(f: HostFrame) => void>();

  constructor(initial: ConnectionState = "open") {
    this.state = initial;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  close() {
    this.setState("closed");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }
  emit(frame: HostFrame) {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
  lastSettingsSubId(): string | undefined {
    return [...this.sent]
      .reverse()
      .find((f): f is Extract<ClientFrame, { type: "subscribe_settings" }> => f.type === "subscribe_settings")
      ?.subId;
  }
}

export function mountScreen(client: HostClient | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const inner = createElement(
    V1I18n,
    null,
    createElement(
      RegistryContext.Provider,
      { value: appAtomRegistry },
      createElement(GeneralSettingsScreen),
    ),
  );
  const tree = client
    ? createElement(HostProvider, {
        value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null },
        children: inner,
      })
    : inner;
  act(() => root.render(tree));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

export function mountHostHook(client: HostClient | null) {
  let latest!: HostGeneralSettingsState;
  function Probe() {
    latest = useHostGeneralSettings();
    return null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const node = createElement(Probe);
  const tree = client
    ? createElement(HostProvider, {
        value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null },
        children: node,
      })
    : node;
  act(() => root.render(tree));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { get: () => latest };
}
