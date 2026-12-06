// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SettingsRouteContent } from "./SettingsRouteContent.tsx";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";

vi.mock("@v1/surfaces", () => ({ V1Boundary: ({ children }: any) => children, SkillsMcpSettingsScreen: () => null, scrollToSettingsTarget: () => {}, setV1Location: () => {} }));
vi.mock("../host/HostProvider.tsx", () => ({ useHostSelector: () => undefined, useOptionalHostClient: () => null }));
vi.mock("../providers/ModelChip.tsx", () => ({ DEFAULT_SELECTION: {}, useBotModelChange: () => ({}) }));
vi.mock("./ProvidersSettingsPage.tsx", () => ({ ProvidersSettingsMain: () => <div>Providers pane</div> }));
vi.mock("./BotsChannelsSettingsPage.tsx", () => ({ BotsChannelsSettingsMain: () => <div>Bots & Channels pane</div> }));
vi.mock("./ProjectsGitSettingsPage.tsx", () => ({ ProjectsGitSettingsMain: () => <div>Projects & Git pane</div> }));
vi.mock("./MemoryStorageSettingsPage.tsx", () => ({ MemoryStorageSettingsMain: () => <div>Memory & Storage pane</div> }));
vi.mock("./SecuritySystemSettingsPage.tsx", () => ({ SecuritySystemSettingsMain: () => <div>Security & System pane</div> }));
vi.mock("./GeneralSettingsPage.tsx", () => ({ GeneralSettingsMain: () => <div>General pane</div> }));
vi.mock("./AccountSettingsPage.tsx", () => ({ SETTINGS_ACCOUNT_PATH: "/settings/account", AccountSettingsMain: () => <div>Account pane</div> }));
vi.mock("./AppearanceSettingsPage.tsx", () => ({ SETTINGS_APPEARANCE_PATH: "/settings/appearance", AppearanceSettingsMain: () => { if (pending) throw pending; if (shouldFail) throw new Error("pane failed"); return <div>Appearance pane</div>; } }));
vi.mock("./PermissionsPage.tsx", () => ({ SETTINGS_PERMISSIONS_PATH: "/settings/permissions", permissionsAvailable: () => true, PermissionsSettingsMain: () => null }));
vi.mock("./ComputerUseSettingsPage.tsx", () => ({ SETTINGS_COMPUTER_USE_PATH: "/settings/computer-use", ComputerUseSettingsMain: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let shouldFail = false;
let pending: Promise<void> | null = null;
afterEach(() => { shouldFail = false; pending = null; vi.restoreAllMocks(); });

it("permanently redirects legacy /settings/devices, /settings/machines, and /settings/routines to their canonical modes and resets settingsPath so re-opening Settings never loops", () => {
  const cases: ReadonlyArray<{ readonly path: string; readonly expected: Record<string, unknown> }> = [
    { path: "/settings/devices", expected: { mode: "fleet", fleetTab: "devices", settingsPath: "/settings/general" } },
    { path: "/settings/machines", expected: { mode: "fleet", fleetTab: "table", settingsPath: "/settings/general" } },
    { path: "/settings/routines", expected: { mode: "routines", settingsPath: "/settings/general" } },
  ];
  for (const tc of cases) {
    const store = new UiStore({ ...DEFAULT_UI, mode: "settings", settingsPath: tc.path }, null);
    const setUi = vi.fn((patch) => store.set(patch));
    const container = document.createElement("div"); document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<SettingsRouteContent ui={store.get()} setUi={setUi} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={tc.path} />));
    expect(setUi).toHaveBeenCalledWith(tc.expected);
    expect(store.get()).toMatchObject(tc.expected);

    // Re-opening Settings via Cmd+, or rail click ({ mode: "settings" }) must open General without bouncing back.
    setUi.mockClear();
    store.set({ mode: "settings" });
    act(() => root.render(<SettingsRouteContent ui={store.get()} setUi={setUi} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} memoryReviewPending={false} recoveryRoute={store.get().settingsPath ?? "/settings/general"} />));
    expect(setUi).not.toHaveBeenCalled();
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/general");
    expect(container.textContent).toContain("General pane");
    act(() => root.unmount()); container.remove();
  }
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
