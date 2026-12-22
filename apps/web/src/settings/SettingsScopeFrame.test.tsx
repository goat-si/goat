// @vitest-environment jsdom
// Settings names the machine it changes: nothing extra for this machine, a frame and a bar with one click back for
// another machine, a neutral bar for all environments.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { HostStatus } from "../host/hostStatus.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { SettingsScopeFrame } from "./SettingsScopeFrame.tsx";
import { SETTINGS_DEVICE_ONLY_PATHS, SettingsScopeProvider, SettingsScopeSentence } from "./settingsScope.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type Machine = FleetSnapshot["machines"][number];
// This machine is the one without a path: the fleet reaches every other machine over one.
const LOCAL: Machine = { status: { machine: { nodeId: "node-a", name: "Mac A" }, state: "online" } };
const REMOTE: Machine = { status: { machine: { nodeId: "node-b", name: "Mac B" }, state: "online", path: "direct" } };
const OFFLINE: Machine = { status: { machine: { nodeId: "node-c", name: "Mac C" }, state: "offline", path: "direct" } };
const SWITCHED_OFF: Machine = { status: { machine: { nodeId: "node-d", name: "Mac D" }, state: "online", enabled: false, path: "direct" } };
const FLEET: readonly Machine[] = [LOCAL, REMOTE, OFFLINE, SWITCHED_OFF];

function makeClient(opts: { machines?: readonly Machine[] | null; remoteSettings?: boolean | null; hub?: string }): HostClient {
  const machines = opts.machines === undefined ? FLEET : opts.machines;
  const supported = opts.remoteSettings === undefined ? true : opts.remoteSettings;
  return {
    setDocumentHidden: () => {},
    hasRemoteSettingsCapability: () => supported === true,
    watchRemoteSettingsCapability: (cb: (on: boolean) => void) => {
      if (supported !== null) cb(supported);
      return () => {};
    },
    watchFleet: (cb: (feed: { snapshot: FleetSnapshot; unavailable: null }) => void) => {
      if (machines) cb({ snapshot: { machines: [...machines] }, unavailable: null });
      return () => {};
    },
    watchHostStatus: (cb: (status: HostStatus) => void) => {
      if (opts.hub) cb({ poolOwner: { v: 1, nodeId: opts.hub, clusterId: "pool", generation: "2", rosterRevision: "3", phase: "ready", roster: { "hub/main": "bot_main" } } } as unknown as HostStatus);
      return () => {};
    },
  } as unknown as HostClient;
}

let root: Root | null = null;
beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

function mount(opts: Parameters<typeof makeClient>[0] & { pathname?: string; tab?: string; selected?: string | null } = {}) {
  const picks: Array<string | null> = [];
  const client = makeClient(opts);
  function Page() {
    const [count, setCount] = useState(0);
    return <button type="button" data-page="" onClick={() => setCount((n) => n + 1)}>{count}</button>;
  }
  function Harness() {
    const [selected, setSelected] = useState<string | null>(opts.selected ?? null);
    return (
      <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }}>
        <SettingsScopeProvider
          pathname={opts.pathname ?? "/settings/general"}
          tab={opts.tab}
          selectedMachineId={selected}
          onSelectMachine={(nodeId) => { picks.push(nodeId); setSelected(nodeId); }}
        >
          <SettingsScopeFrame>
            <SettingsScopeSentence />
            <Page />
          </SettingsScopeFrame>
        </SettingsScopeProvider>
      </HostProvider>
    );
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root!.render(<Harness />));
  const one = <T extends HTMLElement>(selector: string) => container.querySelector<T>(selector);
  return {
    picks,
    one,
    frame: () => one("[data-settings-scope-frame]")!,
    tone: () => one("[data-settings-scope-frame]")!.dataset.settingsScopeFrame,
    bar: () => one("[data-settings-scope-bar]"),
    returnButton: () => one<HTMLButtonElement>("[data-settings-scope-return]"),
  };
}

describe("Settings machine scope frame", () => {
  it("adds nothing for this machine except its tag in the picker", () => {
    const view = mount({ selected: "node-a" });
    expect(view.tone()).toBe("local");
    expect(view.bar()).toBeNull();
    expect(view.one("[data-settings-scope-trigger]")?.textContent).toBe("Mac AThis machine");
  });

  it("frames another machine, names it, and returns to this machine in one click", () => {
    const view = mount({ selected: "node-b" });
    const frame = view.frame();
    expect(view.tone()).toBe("remote");
    expect(view.one("[data-settings-scope-bar-text]")?.textContent).toContain("Editing remote machine: Mac B (not this device)");
    expect(view.one("[data-settings-scope-trigger]")?.textContent).toBe("Remote · Mac B");
    act(() => view.one("[data-page]")!.click());
    expect(view.returnButton()?.textContent).toBe("Switch to this machine (Mac A)");
    act(() => view.returnButton()!.click());
    expect(view.picks).toEqual(["node-a"]);
    expect(view.tone()).toBe("local");
    expect(view.bar()).toBeNull();
    // Same frame, same page state, and keyboard focus lands on the frame, which now names this machine.
    expect(view.frame()).toBe(frame);
    expect(view.one("[data-page]")?.textContent).toBe("1");
    expect(document.activeElement).toBe(frame);
    expect(frame.getAttribute("aria-label")).toBe("Machine scope: Mac A");
  });

  it("gives all environments a neutral bar with the online count", () => {
    const view = mount();
    expect(view.tone()).toBe("all");
    expect(view.bar()?.dataset.settingsScopeBar).toBe("all");
    expect(view.one("[data-settings-scope-bar-text]")?.textContent).toBe("All environments2 of 4 online");
    act(() => view.returnButton()!.click());
    expect(view.picks).toEqual(["node-a"]);
  });

  it("says when the other machine is offline or switched off", () => {
    expect(mount({ selected: "node-c" }).one("[data-settings-scope-bar-state]")?.textContent).toBe("Offline");
    act(() => root!.unmount());
    expect(mount({ selected: "node-d" }).one("[data-settings-scope-bar-state]")?.textContent).toBe("Switched off");
  });

  it("frames the remote hub Bots & Channels opens on by default, and returns to this machine by name", () => {
    const view = mount({ pathname: "/settings/bots-channels", hub: "node-b" });
    expect(view.tone()).toBe("remote");
    act(() => view.returnButton()!.click());
    expect(view.picks).toEqual(["node-a"]);
    expect(view.tone()).toBe("local");
  });

  it("offers no return when no machine of the fleet is this one", () => {
    const view = mount({ machines: [REMOTE] });
    expect(view.tone()).toBe("remote");
    expect(view.returnButton()).toBeNull();
  });

  it("gives a way back when an older host can't open the selected machine", () => {
    const view = mount({ selected: "node-b", remoteSettings: false, machines: null });
    expect(view.tone()).toBe("unavailable");
    expect(view.one("[data-settings-scope-bar-text]")?.textContent).toContain("older GOAT 2");
    expect(view.returnButton()?.textContent).toBe("Switch to this machine");
    act(() => view.returnButton()!.click());
    expect(view.picks).toEqual([null]);
    expect(view.tone()).toBe("local");
  });

  it("stays quiet while the selection loads", () => {
    expect(mount({ selected: "node-b", remoteSettings: null }).tone()).toBe("local");
  });

  it("never frames pages and tabs that don't follow the selected machine", () => {
    const cases: Array<{ pathname: string; tab?: string }> = [
      ...[...SETTINGS_DEVICE_ONLY_PATHS].map((pathname) => ({ pathname })),
      { pathname: "/settings/general", tab: "shortcuts" },
      { pathname: "/settings/memory-storage", tab: "archived" },
      { pathname: "/settings/security-system", tab: "developer" },
      { pathname: "/settings/security-system", tab: "about" },
    ];
    for (const entry of cases) {
      const view = mount({ ...entry, selected: "node-b" });
      expect(view.tone(), JSON.stringify(entry)).toBe("local");
      expect(view.one("[data-settings-scope-trigger]"), JSON.stringify(entry)).toBeNull();
      act(() => root!.unmount());
    }
    expect(mount({ pathname: "/settings/security-system", tab: "secrets", selected: "node-b" }).tone()).toBe("remote");
  });

  it("says where rows of the page still change this device", () => {
    const note = (pathname: string, tab?: string) => {
      const text = mount({ pathname, ...(tab ? { tab } : {}), selected: "node-b" }).one("[data-settings-scope-bar-note]")?.textContent ?? null;
      act(() => root!.unmount());
      return text;
    };
    expect(note("/settings/general", "general")).toBe("App preferences here still change this device.");
    expect(note("/settings/general", "notifications")).not.toBeNull();
    expect(note("/settings/browser")).not.toBeNull();
    expect(note("/settings/providers")).toBeNull();
  });

  it("reads in Korean", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const view = mount({ selected: "node-b", pathname: "/settings/providers" });
    expect(view.one("[data-settings-scope-bar-text]")?.textContent).toBe("원격 기기 설정 중: Mac B (이 기기 아님)");
    expect(view.returnButton()?.textContent).toBe("이 기기로 전환 (Mac A)");
  });
});
