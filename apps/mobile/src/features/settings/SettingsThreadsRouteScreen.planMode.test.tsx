import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { AsyncResult } from "effect/reactivity";
import { afterEach, expect, it, vi } from "vite-plus/test";

// Owner 2026-12-05: Plan mode is off. Settings > Threads shows no Plan Mode switch, even for a phone that saved the
// old preference as on.
const { Children, saved } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => children,
  saved: vi.fn(),
}));
const planSwitch = vi.hoisted(() => ({ on: false }));
vi.mock("@goat/client-runtime/goat2/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return planSwitch.on;
  },
}));
vi.mock("react-native", () => ({ View: Children, Platform: { OS: "ios", select: (v: Record<string, unknown>) => v.ios } }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("../../i18n/I18nProvider", () => ({ useGT: () => (source: string) => source }));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => AsyncResult.success({ planModeEnabled: true, workingShelfEnabled: true }),
  useAtomSet: () => saved,
}));
vi.mock("../../state/preferences", () => ({ mobilePreferencesAtom: {}, updateMobilePreferencesAtom: {} }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => false, useEnvironmentsWithScope: () => new Set() }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/ScreenScrollView", () => ({ ScreenScrollView: Children }));
vi.mock("../../components/ui/AppText", () => ({ AppText: Children }));
vi.mock("./components/AutoSettleDaysField", () => ({ AutoSettleDaysField: () => null }));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title: string; children?: ReactNode }) => (
    <section aria-label={title}>{children}</section>
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: ({ label }: { label: string }) => <div role="switch" aria-label={label} />,
}));
vi.mock("./components/SettingsScreen", () => ({ SettingsScreen: Children }));
vi.mock("./components/SettingsProjectOverridesSection", () => ({ SettingsProjectOverridesSection: () => null }));
vi.mock("./ToolCallVisibilitySection", () => ({ ToolCallVisibilitySection: () => null }));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  AndroidSettingsEnvironmentFilter: () => null,
  SettingsEnvironmentFilterHeader: () => null,
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({ selectedTargets: [], projectGroups: [], selectedProjectKey: null }),
}));
vi.mock("./useSettingsWriter", () => ({ useSettingsWriter: () => vi.fn() }));

import { SettingsThreadsRouteScreen } from "./SettingsThreadsRouteScreen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  planSwitch.on = false;
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

it("renders no Plan Mode switch even when the saved preference is on", () => {
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(<SettingsThreadsRouteScreen />));
  const switches = [...host.querySelectorAll('[role="switch"]')].map((node) => node.getAttribute("aria-label"));
  expect(switches).toContain("Working section");
  expect(switches).not.toContain("Plan Mode");
  expect(host.querySelector('section[aria-label="Legacy"]')).toBeNull();
  expect(host.textContent ?? "").not.toContain("Plan Mode");
  expect(host.textContent ?? "").not.toContain("Build and Plan");
});

// Plan mode on: Plan follows each engine's host capability, so the screen explains where Build and Plan live and
// still offers no per-phone Plan Mode switch (GOAT 1 had one under Legacy, SettingsThreadsRouteScreen.tsx:278-292
// at 916b5ccc1b2).
it("explains where Build and Plan live, with no Plan Mode switch, when Plan mode is on", () => {
  planSwitch.on = true;
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(<SettingsThreadsRouteScreen />));
  expect(host.textContent ?? "").toContain(
    "Build and Plan are available in thread settings when the selected engine supports Plan mode.",
  );
  const switches = [...host.querySelectorAll('[role="switch"]')].map((node) => node.getAttribute("aria-label"));
  expect(switches).not.toContain("Plan Mode");
  expect(host.querySelector('section[aria-label="Legacy"]')).toBeNull();
});
