// @vitest-environment jsdom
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
vi.mock("./ProvidersSettingsPage.tsx", () => ({ ProvidersSettingsMain: () => <div>Providers pane</div> }));
vi.mock("./BotsChannelsSettingsPage.tsx", () => ({ BotsChannelsSettingsMain: () => <div>Bots & Channels pane</div> }));
vi.mock("./ProjectsGitSettingsPage.tsx", () => ({ ProjectsGitSettingsMain: () => <div>Projects & Git pane</div> }));
vi.mock("./MemoryStorageSettingsPage.tsx", () => ({ MemoryStorageSettingsMain: () => <div>Memory & Storage pane</div> }));
// The Browser page's chunk arrives only when a test releases it (P14-4b: each page is its own chunk).
const browserPageChunk = vi.hoisted(() => {
  let release!: () => void;
  const arrived = new Promise<void>((done) => { release = done; });
  return { arrived, release };
});
vi.mock("./BrowserSettingsPage.tsx", async () => {
  await browserPageChunk.arrived;
  return { BrowserSettingsMain: () => <div>Browser pane</div> };
});
vi.mock("./SecuritySystemSettingsPage.tsx", () => ({
  SecuritySystemSettingsMain: () => <div>Security & System pane</div>,
  VaultSecretsPage: () => <div>Vault & Secrets pane</div>,
}));
vi.mock("./FleetSettingsPage.tsx", () => ({
  SETTINGS_FLEET_PATH: "/settings/fleet",
  FleetSettingsMain: ({ tab, onOpenDevices, onOpenMachineSettings }: any) => (
    <div data-mock-fleet-page="" data-tab={tab}>
      Fleet pane ({tab})
      <button type="button" data-mock-fleet-to-devices="" onClick={onOpenDevices}>Devices</button>
      <button type="button" data-mock-fleet-to-machines="" onClick={() => onOpenMachineSettings("mac-b")}>Machines</button>
    </div>
  ),
}));
vi.mock("./MachinesSettingsPage.tsx", () => ({
  SETTINGS_MACHINES_PATH: "/settings/machines",
  MachinesSettingsMain: ({ machineId }: any) => <div data-mock-machines-page="">Machines pane ({machineId ?? "default"})</div>,
}));
vi.mock("./DevicesSettingsPage.tsx", () => ({
  SETTINGS_DEVICES_PATH: "/settings/devices",
  DevicesSettingsMain: () => <div data-mock-devices-page="">Devices pane</div>,
}));
vi.mock("./GeneralSettingsPage.tsx", () => ({ GeneralSettingsMain: () => <div>General pane</div> }));
vi.mock("./AccountSettingsPage.tsx", () => ({
  SETTINGS_ACCOUNT_PATH: "/settings/account",
  AccountSettingsMain: ({ onOpenMachines, onOpenFleetControlCenter }: any) => (
    <div>
      Account pane
      <button type="button" data-mock-account-machines="" onClick={onOpenMachines}>Machines</button>
      <button type="button" data-mock-account-fleet="" onClick={onOpenFleetControlCenter}>Fleet</button>
    </div>
  ),
}));
vi.mock("./AppearanceSettingsPage.tsx", () => ({ SETTINGS_APPEARANCE_PATH: "/settings/appearance", AppearanceSettingsMain: () => { if (pending) throw pending; if (shouldFail) throw new Error("pane failed"); return <div>Appearance pane</div>; } }));
vi.mock("./PermissionsPage.tsx", () => ({ SETTINGS_PERMISSIONS_PATH: "/settings/permissions", permissionsAvailable: () => true, PermissionsSettingsMain: () => null }));
// The Computer use page's chunk never loads (each fetch counted).
const computerUseChunk = vi.hoisted(() => ({ fetches: 0 }));
vi.mock("./ComputerUseSettingsPage.tsx", async () => {
  computerUseChunk.fetches += 1;
  throw new TypeError("Failed to fetch dynamically imported module: /assets/ComputerUseSettingsPage-x.js");
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let shouldFail = false;
let pending: Promise<void> | null = null;
afterEach(() => { shouldFail = false; pending = null; vi.restoreAllMocks(); });

it("renders Fleet, Machines, and Devices directly inside Settings with zero redirect bounce and preserves ?scopeMachine=", () => {
  const store = new UiStore(
    { ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/general", settingsSearch: { scopeMachine: "node-mac-b" } },
    null,
  );
  const setUi = vi.fn((patch) => store.set(patch));
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const renderCurrent = () =>
    act(() =>
      root.render(
        <SettingsRouteContent
          ui={store.get()}
          setUi={setUi}
          rail={null}
          renderTopBar={() => null}
          responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }}
          wrapFrameSidebar={(content) => content}
          settingsHash=""
          setSettingsHash={() => {}}
          railCustomized={false}
          rows={[]}
          cards={{}}
          memoryReviewPending={false}
          recoveryRoute={store.get().settingsPath ?? "/settings/general"}
        />,
      ),
    );

  renderCurrent();

  for (const [targetPath, expectedText] of [
    ["/settings/fleet", "Fleet pane (table)"],
    ["/settings/machines", "Machines pane (default)"],
    ["/settings/devices", "Devices pane"],
  ] as const) {
    setUi.mockClear();
    const btn = container.querySelector<HTMLButtonElement>(`[data-settings-section="${targetPath}"]`);
    expect(btn).not.toBeNull();
    act(() => btn?.click());
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe(targetPath);
    expect(store.get().settingsSearch?.scopeMachine).toBe("node-mac-b");
    renderCurrent();
    expect(store.get().mode).toBe("settings");
    expect(container.textContent).toContain(expectedText);
  }

  // Navigating from Fleet -> Machines and Fleet -> Devices stays inside Settings.
  act(() => container.querySelector<HTMLButtonElement>('[data-settings-section="/settings/fleet"]')?.click());
  renderCurrent();
  act(() => container.querySelector<HTMLButtonElement>("[data-mock-fleet-to-machines]")?.click());
  renderCurrent();
  expect(store.get().mode).toBe("settings");
  expect(store.get().settingsPath).toBe("/settings/machines");
  expect(store.get().settingsSearch).toEqual({ scopeMachine: "node-mac-b", machineId: "mac-b" });
  expect(container.textContent).toContain("Machines pane (mac-b)");

  act(() => container.querySelector<HTMLButtonElement>('[data-settings-section="/settings/fleet"]')?.click());
  renderCurrent();
  act(() => container.querySelector<HTMLButtonElement>("[data-mock-fleet-to-devices]")?.click());
  renderCurrent();
  expect(store.get().mode).toBe("settings");
  expect(store.get().settingsPath).toBe("/settings/devices");
  expect(container.textContent).toContain("Devices pane");

  // Account links to Machines and Fleet also stay inside Settings.
  act(() => container.querySelector<HTMLButtonElement>('[data-settings-section="/settings/account"]')?.click());
  renderCurrent();
  act(() => container.querySelector<HTMLButtonElement>("[data-mock-account-machines]")?.click());
  expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/machines" });
  act(() => container.querySelector<HTMLButtonElement>('[data-settings-section="/settings/account"]')?.click());
  renderCurrent();
  act(() => container.querySelector<HTMLButtonElement>("[data-mock-account-fleet]")?.click());
  expect(store.get()).toMatchObject({ mode: "settings", settingsPath: "/settings/fleet" });

  act(() => root.unmount());
  container.remove();
});

it("permanently redirects legacy /settings/routines to Routines mode and resets settingsPath so re-opening Settings never loops", () => {
  const store = new UiStore({ ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/routines" }, null);
  const setUi = vi.fn((patch) => store.set(patch));
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(<SettingsRouteContent ui={store.get()} setUi={setUi} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute="/settings/routines" />));
  expect(setUi).toHaveBeenCalledWith({ mode: "routines", settingsPath: "/settings/general" });
  expect(store.get()).toMatchObject({ mode: "routines", settingsPath: "/settings/general" });

  // Re-opening Settings via Cmd+, or rail click ({ mode: "settings" }) must open General without bouncing back.
  setUi.mockClear();
  store.set({ mode: "settings" });
  act(() => root.render(<SettingsRouteContent ui={store.get()} setUi={setUi} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={store.get().settingsPath ?? "/settings/general"} />));
  expect(setUi).not.toHaveBeenCalled();
  expect(store.get().mode).toBe("settings");
  expect(store.get().settingsPath).toBe("/settings/general");
  expect(container.textContent).toContain("General pane");
  act(() => root.unmount()); container.remove();
});

it("preserves ?scopeMachine= when navigating between canonical Settings sections", () => {
  const setUi = vi.fn();
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/general", settingsSearch: { scopeMachine: "node-mac-b" } }} setUi={setUi} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute="/settings/general" />));
  const navBtn = container.querySelector<HTMLButtonElement>('[data-settings-section="/settings/projects-git"]');
  expect(navBtn).not.toBeNull();
  act(() => navBtn?.click());
  expect(setUi).toHaveBeenCalledWith({
    settingsPath: "/settings/projects-git",
    settingsSearch: { scopeMachine: "node-mac-b" },
  });
  act(() => root.unmount()); container.remove();
});

it("keeps the Settings navigation node, focus, and scroll through page changes, loading, and pane recovery", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const render = (path: string) => act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: path }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={path} />));
  render("/settings/general");
  const nav = container.querySelector<HTMLElement>("[data-settings-nav]")!;
  const input = nav.querySelector<HTMLInputElement>("input")!;
  input.focus(); nav.scrollTop = 91;
  const unchanged = () => { expect(container.querySelector("[data-settings-nav]")).toBe(nav); expect(document.activeElement).toBe(input); expect(nav.scrollTop).toBe(91); };
  render("/settings/providers"); unchanged(); expect(container.textContent).toContain("Providers pane");
  render("/settings/account"); unchanged(); expect(container.textContent).toContain("Account pane");
  let resolve!: () => void;
  sessionStorage.setItem("goat2:chunk-reload:/settings/appearance", "1");
  pending = new Promise<void>((done) => { resolve = done; });
  render("/settings/appearance"); unchanged();
  expect(container.textContent).not.toContain("Appearance pane");
  expect(sessionStorage.getItem("goat2:chunk-reload:/settings/appearance")).toBe("1");
  shouldFail = true;
  await act(async () => { pending = null; resolve(); });
  unchanged();
  expect(container.querySelector("[data-error-boundary-details]")?.textContent).toContain("pane failed");
  expect(sessionStorage.getItem("goat2:chunk-reload:/settings/appearance")).toBe("1");
  shouldFail = false;
  act(() => container.querySelector<HTMLButtonElement>("[data-error-boundary-retry]")!.click());
  unchanged(); expect(container.textContent).toContain("Appearance pane");
  expect(sessionStorage.getItem("goat2:chunk-reload:/settings/appearance")).toBeNull();
  act(() => root.unmount()); container.remove();
});

it("keeps a page's chunk reload guard until that page's own chunk has loaded and the page committed", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const route = "/settings/browser";
  sessionStorage.setItem("goat2:chunk-reload:" + route, "1");
  act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: route }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={route} />));
  // The route placeholder shows and the guard stays set: a chunk that failed now would reload once, not forever.
  expect(container.textContent).not.toContain("Browser pane");
  expect(container.querySelector('[data-settings-nav] ~ * [role="status"], [role="status"]')).not.toBeNull();
  expect(sessionStorage.getItem("goat2:chunk-reload:" + route)).toBe("1");
  browserPageChunk.release();
  // Polls until the page's chunk resolved and React committed it (each attempt flushes React's work).
  await vi.waitFor(async () => {
    await act(async () => { await browserPageChunk.arrived; });
    expect(container.textContent).toContain("Browser pane");
  });
  expect(sessionStorage.getItem("goat2:chunk-reload:" + route)).toBeNull();
  act(() => root.unmount()); container.remove();
});

it("a page whose chunk fails shows the route's error once its one reload is spent, and does not fetch again in a loop", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const route = "/settings/computer-use";
  // The page already reloaded once for this route, so the failure shows the route's error in place of another reload.
  sessionStorage.setItem("goat2:chunk-reload:" + route, "1");
  act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: route }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={route} />));
  await vi.waitFor(async () => {
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector("[data-error-boundary-details]")).not.toBeNull();
  });
  const fetches = computerUseChunk.fetches;
  // At most the idle preload and this mount fetched, and nothing fetches while the error shows.
  expect(fetches).toBeLessThanOrEqual(2);
  for (let i = 0; i < 3; i++) await act(async () => { await Promise.resolve(); });
  expect(computerUseChunk.fetches).toBe(fetches);
  expect(sessionStorage.getItem("goat2:chunk-reload:" + route)).toBe("1");
  act(() => root.unmount()); container.remove();
});

it("puts every Settings page inside the machine scope frame", async () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const panes: ReadonlyArray<readonly [string, string]> = [
    ["/settings/general", "General pane"], ["/settings/appearance", "Appearance pane"], ["/settings/account", "Account pane"],
    ["/settings/providers", "Providers pane"], ["/settings/bots-channels", "Bots & Channels pane"],
    ["/settings/devices", "Devices pane"], ["/settings/secrets", "Vault & Secrets pane"],
    ["/settings/projects-git", "Projects & Git pane"], ["/settings/memory-storage", "Memory & Storage pane"],
    ["/settings/fleet", "Fleet pane"], ["/settings/machines", "Machines pane"], ["/settings/security-system", "Security & System pane"],
  ];
  for (const [route, pane] of panes) {
    await act(async () => { root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: route }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={route} />); });
    await vi.waitFor(async () => {
      await act(async () => { await Promise.resolve(); });
      expect(container.querySelector("[data-settings-scope-frame]")?.textContent, route).toContain(pane);
    });
  }
  act(() => root.unmount()); container.remove();
});
