// @vitest-environment jsdom
// Regression: tabs on tabbed Settings pages must switch when the page was entered through a legacy path
// (rail Memory -> /settings/memory, /settings/about, /settings/notifications, ...).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SettingsRouteContent } from "./SettingsRouteContent.tsx";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";

vi.mock("../surfaces.ts", () => ({
  V1Boundary: ({ children }: any) => children,
  SkillsMcpSettingsScreen: () => null,
  setV1Location: () => {},
  targetNewThreadMachine: () => {},
}));
vi.mock("../surfaces.settings.ts", () => ({
  scrollToSettingsTarget: () => {},
}));
vi.mock("../host/HostProvider.tsx", () => ({ useHostSelector: () => undefined, useOptionalHostClient: () => null }));
vi.mock("../providers/ModelChip.tsx", () => ({ DEFAULT_SELECTION: {}, useBotModelChange: () => ({}) }));

const { tabbed } = vi.hoisted(() => ({
  tabbed: (page: string, tabs: readonly string[]) => ({ tab, onSelectTab }: any) => (
    <div data-mock-page={page} data-tab={tab}>
      {tabs.map((t) => (
        <button key={t} type="button" data-mock-tab={t} onClick={() => onSelectTab(t)}>{t}</button>
      ))}
    </div>
  ),
}));
vi.mock("./GeneralSettingsPage.tsx", () => ({ GeneralSettingsMain: tabbed("general", ["general", "notifications", "shortcuts"]) }));
vi.mock("./MemoryStorageSettingsPage.tsx", () => ({ MemoryStorageSettingsMain: tabbed("memory-storage", ["memory", "storage", "archived"]) }));
vi.mock("./SecuritySystemSettingsPage.tsx", () => ({
  SecuritySystemSettingsMain: tabbed("security-system", ["secrets", "os-permissions", "developer", "about"]),
  VaultSecretsPage: () => <div data-mock-page="secrets">Vault pane</div>,
}));
vi.mock("./BrowserSettingsPage.tsx", () => ({ BrowserSettingsMain: () => <div data-mock-page="browser">Browser pane</div> }));
vi.mock("./FleetSettingsPage.tsx", () => ({ SETTINGS_FLEET_PATH: "/settings/fleet", FleetSettingsMain: tabbed("fleet", ["table", "routing", "analysis"]) }));
vi.mock("./ProvidersSettingsPage.tsx", () => ({ ProvidersSettingsMain: () => null }));
vi.mock("./BotsChannelsSettingsPage.tsx", () => ({ BotsChannelsSettingsMain: () => null }));
vi.mock("./ProjectsGitSettingsPage.tsx", () => ({ ProjectsGitSettingsMain: () => null }));
vi.mock("./MachinesSettingsPage.tsx", () => ({ SETTINGS_MACHINES_PATH: "/settings/machines", MachinesSettingsMain: () => null }));
vi.mock("./DevicesSettingsPage.tsx", () => ({ SETTINGS_DEVICES_PATH: "/settings/devices", DevicesSettingsMain: () => null }));
vi.mock("./AccountSettingsPage.tsx", () => ({ SETTINGS_ACCOUNT_PATH: "/settings/account", AccountSettingsMain: () => null }));
vi.mock("./AppearanceSettingsPage.tsx", () => ({ SETTINGS_APPEARANCE_PATH: "/settings/appearance", AppearanceSettingsMain: () => null }));
vi.mock("./PermissionsPage.tsx", () => ({ SETTINGS_PERMISSIONS_PATH: "/settings/permissions", permissionsAvailable: () => true, PermissionsSettingsMain: () => null }));
vi.mock("./ComputerUseSettingsPage.tsx", () => ({ SETTINGS_COMPUTER_USE_PATH: "/settings/computer-use", ComputerUseSettingsMain: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => { while (cleanups.length) cleanups.pop()!(); });

function mountSettings(settingsPath: string, settingsSearch: Record<string, string> = {}) {
  const store = new UiStore({ ...DEFAULT_UI, mode: "settings", settingsPath, settingsSearch }, null);
  let hash = "";
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = () =>
    act(() =>
      root.render(
        <SettingsRouteContent
          ui={store.get()}
          setUi={(patch) => store.set(patch)}
          rail={null}
          renderTopBar={() => null}
          responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }}
          wrapFrameSidebar={(content) => content}
          settingsHash={hash}
          setSettingsHash={(next) => { hash = next; }}
          railCustomized={false}
          rows={[]}
          cards={{}}
          memoryReviewPending={false}
          recoveryRoute={store.get().settingsPath ?? "/settings/general"}
        />,
      ),
    );
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  render();
  const activeTab = () => container.querySelector<HTMLElement>("[data-mock-page]")?.dataset.tab;
  const page = () => container.querySelector<HTMLElement>("[data-mock-page]")?.dataset.mockPage;
  const clickTab = (tab: string) => {
    const btn = container.querySelector<HTMLButtonElement>(`[data-mock-tab="${tab}"]`);
    expect(btn, `tab button ${tab}`).not.toBeNull();
    act(() => btn!.click());
    render();
  };
  return { store, activeTab, page, clickTab };
}

it.each([
  ["/settings/memory", "memory-storage", "/settings/memory-storage", "memory", ["storage", "archived", "memory"]],
  ["/settings/storage", "memory-storage", "/settings/memory-storage", "storage", ["memory", "archived", "storage"]],
  ["/settings/archived", "memory-storage", "/settings/memory-storage", "archived", ["storage", "memory"]],
  ["/settings/notifications", "general", "/settings/general", "notifications", ["general", "shortcuts", "notifications"]],
  ["/settings/keybindings", "general", "/settings/general", "shortcuts", ["general", "notifications"]],
  ["/settings/voice", "general", "/settings/general", "shortcuts", ["notifications", "general"]],
  ["/settings/about", "security-system", "/settings/security-system", "about", ["os-permissions", "developer", "about"]],
  ["/settings/permissions", "security-system", "/settings/security-system", "os-permissions", ["developer", "about"]],
  ["/settings/developer", "security-system", "/settings/security-system", "developer", ["about", "os-permissions"]],
  ["/settings/diagnostics", "security-system", "/settings/security-system", "developer", ["about"]],
  ["/fleet", "fleet", "/settings/fleet", "table", ["routing", "analysis", "table"]],
] as const)("entered via %s, every %s tab switches and the path becomes canonical", (legacyPath, page, canonical, initialTab, clicks) => {
  const ui = mountSettings(legacyPath, { scopeMachine: "node-mac-b" });
  expect(ui.page()).toBe(page);
  expect(ui.activeTab()).toBe(initialTab);
  for (const tab of clicks) {
    ui.clickTab(tab);
    expect(ui.activeTab()).toBe(tab);
    expect(ui.store.get().settingsPath).toBe(canonical);
    expect(ui.store.get().settingsSearch).toEqual({ scopeMachine: "node-mac-b", tab });
  }
});

it("re-entering a legacy path after switching tabs opens that path's tab again", () => {
  const ui = mountSettings("/settings/memory");
  ui.clickTab("storage");
  expect(ui.activeTab()).toBe("storage");
  // Rail Memory button / Bot Inspector "Open memory" reopen the legacy path with a scope-only search.
  act(() => ui.store.set({ settingsPath: "/settings/memory", settingsSearch: {} }));
  ui.clickTab("archived");
  expect(ui.activeTab()).toBe("archived");
});
