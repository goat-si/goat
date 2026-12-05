// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SettingsRouteContent } from "./SettingsRouteContent.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";

vi.mock("@v1/surfaces", () => ({ V1Boundary: ({ children }: any) => children, SkillsMcpSettingsScreen: () => null, scrollToSettingsTarget: () => {}, setV1Location: () => {} }));
vi.mock("../host/HostProvider.tsx", () => ({ useHostSelector: () => undefined, useOptionalHostClient: () => null }));
vi.mock("../providers/ModelChip.tsx", () => ({ DEFAULT_SELECTION: {}, useBotModelChange: () => ({}) }));
vi.mock("../providers/ProvidersMode.tsx", () => ({ ProvidersContent: () => <div>Providers pane</div> }));
vi.mock("../providers/BotSettings.tsx", () => ({ BotSettingsMain: () => null }));
vi.mock("./GeneralSettingsPage.tsx", () => ({ GeneralSettingsMain: () => <div>General pane</div> }));
vi.mock("./AccountSettingsPage.tsx", () => ({ SETTINGS_ACCOUNT_PATH: "/settings/account", AccountSettingsMain: () => <div>Account pane</div> }));
vi.mock("./AppearanceSettingsPage.tsx", () => ({ SETTINGS_APPEARANCE_PATH: "/settings/appearance", AppearanceSettingsMain: () => { if (pending) throw pending; if (shouldFail) throw new Error("pane failed"); return <div>Appearance pane</div>; } }));
vi.mock("./PermissionsPage.tsx", () => ({ SETTINGS_PERMISSIONS_PATH: "/settings/permissions", permissionsAvailable: () => true, PermissionsSettingsMain: () => null }));
vi.mock("./ComputerUseSettingsPage.tsx", () => ({ SETTINGS_COMPUTER_USE_PATH: "/settings/computer-use", ComputerUseSettingsMain: () => null }));
vi.mock("./DevicesSettingsPage.tsx", () => ({ DevicesSettingsMain: () => <div>Devices pane</div> }));
vi.mock("./DeveloperSettingsPage.tsx", () => ({ SETTINGS_DEVELOPER_PATH: "/settings/developer", DeveloperSettingsMain: () => null }));
vi.mock("./NotificationsPage.tsx", () => ({ SETTINGS_NOTIFICATIONS_PATH: "/settings/notifications", NotificationsSettingsMain: () => null }));
vi.mock("./VoiceSettingsPage.tsx", () => ({ SETTINGS_VOICE_PATH: "/settings/voice", VoiceSettingsMain: () => null, VoiceMicIcon: () => null }));
vi.mock("./ShortcutsSettingsPage.tsx", () => ({ SETTINGS_KEYBINDINGS_PATH: "/settings/keybindings", ShortcutsSettingsMain: () => null }));
vi.mock("./StorageSettingsPage.tsx", () => ({ SETTINGS_STORAGE_PATH: "/settings/storage", StorageSettingsMain: () => null }));
vi.mock("./MemorySettingsPage.tsx", () => ({ SETTINGS_MEMORY_PATH: "/settings/memory", MemorySettingsMain: () => null }));
vi.mock("./SnapShotSettingsPage.tsx", () => ({ SETTINGS_SNAP_SHOT_PATH: "/settings/snapshots", SnapShotSettingsMain: () => null }));
vi.mock("./AboutSettingsPage.tsx", () => ({ SETTINGS_ABOUT_PATH: "/settings/about", AboutSettingsMain: () => null }));
vi.mock("./MachinesSettingsPage.tsx", () => ({ SETTINGS_MACHINES_PATH: "/settings/machines", MachinesSettingsMain: () => null }));
vi.mock("./ProjectsSettingsPage.tsx", () => ({ ProjectsSettingsMain: () => null }));
vi.mock("./SourceControlSettingsPage.tsx", () => ({ SourceControlSettingsMain: () => null }));
vi.mock("./ChannelsSettingsPage.tsx", () => ({ ChannelsSettingsMain: () => null }));
vi.mock("./SecretsSettingsPage.tsx", () => ({ SecretsSettingsMain: () => null }));
vi.mock("./RoutinesSettingsPage.tsx", () => ({ RoutinesGlobalSettingsMain: () => null }));
vi.mock("./ArchivedThreadsPage.tsx", () => ({ ArchivedThreadsMain: () => null }));
vi.mock("./PlannedSettingsPage.tsx", () => ({ PlannedSettingsPage: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let shouldFail = false;
let pending: Promise<void> | null = null;
afterEach(() => { shouldFail = false; pending = null; vi.restoreAllMocks(); });

it("opens Settings › Devices at /settings/devices", () => {
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/devices" }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} settingsBot={null} memoryReviewPending={false} recoveryRoute="/settings/devices" />));
  expect(container.textContent).toContain("Devices pane");
  expect(container.querySelector('[data-settings-section="/settings/devices"]')?.getAttribute("aria-current")).toBe("page");
  act(() => root.unmount()); container.remove();
});

it("keeps the Settings navigation node, focus, and scroll through page changes, loading, and pane recovery", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  const render = (path: string) => act(() => root.render(<SettingsRouteContent ui={{ ...DEFAULT_UI, mode: "settings", settingsPath: path }} setUi={() => {}} rail={null} renderTopBar={() => null} responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content} settingsHash="" setSettingsHash={() => {}} railCustomized={false} rows={[]} cards={{}} settingsBot={null} memoryReviewPending={false} recoveryRoute={path} />));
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
