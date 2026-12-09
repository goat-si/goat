// @vitest-environment jsdom
// #4778: a machine switched Off here reads "Switched off" in the Settings scope picker, never "Offline".
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { SettingsScopeProvider, SettingsScopeSentence } from "./settingsScope.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: { nodeId: "node-a", name: "Mac A" }, state: "online" } },
    // Pen still sees Mac B (presence online), but it is switched Off here.
    { status: { machine: { nodeId: "node-b", name: "Mac B" }, state: "online", enabled: false } },
    { status: { machine: { nodeId: "node-c", name: "Mac C" }, state: "offline" } },
  ],
};

const fakeClient = {
  setDocumentHidden: () => {},
  hasRemoteSettingsCapability: () => true,
  watchRemoteSettingsCapability: (cb: (on: boolean) => void) => (cb(true), () => {}),
  watchFleet: (cb: (feed: { snapshot: FleetSnapshot; unavailable: null }) => void) => (cb({ snapshot: FLEET, unavailable: null }), () => {}),
} as unknown as HostClient;

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

function mount(selected: string): HTMLElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <SettingsScopeProvider pathname="/settings/general" selectedMachineId={selected} onSelectMachine={() => {}}>
          <SettingsScopeSentence />
        </SettingsScopeProvider>
      </HostProvider>,
    );
  });
  return container;
}

describe("Settings scope badge for a machine switched Off (#4778)", () => {
  it("says Switched off on the trigger and in the menu, and Offline only for an offline machine", () => {
    setWebLocaleForTest("en");
    const container = mount("node-b");
    expect(container.querySelector("[data-settings-scope-offline]")?.textContent).toBe("Switched off");
    act(() => container.querySelector<HTMLButtonElement>("[data-settings-scope-trigger]")!.click());
    const row = (nodeId: string) => container.querySelector(`[data-settings-scope-option="${nodeId}"]`)?.textContent ?? "";
    expect(row("node-b")).toBe("Mac BSwitched off");
    expect(row("node-c")).toBe("Mac COffline");
    expect(row("node-a")).not.toMatch(/Offline|Switched off/);
  });

  it("reads from the catalog in other languages", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const container = mount("node-b");
    expect(container.querySelector("[data-settings-scope-offline]")?.textContent).not.toBe("오프라인");
    expect(container.querySelector("[data-settings-scope-offline]")?.textContent).toBe("꺼짐");
  });
});

