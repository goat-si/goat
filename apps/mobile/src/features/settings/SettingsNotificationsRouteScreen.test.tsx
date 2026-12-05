// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Linking: { openURL: vi.fn(), openSettings: vi.fn() },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@clerk/expo", () => ({ useAuth: () => ({ isLoaded: true, isSignedIn: false }) }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => ({ _tag: "Initial" }), useAtomSet: () => vi.fn() }));
vi.mock("../cloud/publicConfig", () => ({
  hasCloudPublicConfig: () => false,
  resolveRelayClerkTokenOptions: () => ({}),
}));
vi.mock("../cloud/managedRelayState", () => ({ refreshManagedRelayEnvironments: vi.fn() }));
vi.mock("../../lib/runtime", () => ({ runtime: {} }));
vi.mock("../agent-awareness/capabilities", () => ({ supportsAgentAwarenessPush: () => false }));
vi.mock("../agent-awareness/androidNotifications", () => ({
  openAndroidLiveUpdateSettings: vi.fn(),
  supportsAndroidLiveUpdateSettings: () => false,
}));
vi.mock("../agent-awareness/liveActivityPreferences", () => ({ setLiveActivityUpdatesEnabled: vi.fn() }));
vi.mock("../agent-awareness/notificationPermissions", () => ({ requestAgentNotificationPermission: {} }));
vi.mock("../agent-awareness/remoteRegistration", () => ({
  getAgentAwarenessRegistrationStatus: () => "unknown",
  refreshAgentAwarenessRegistration: vi.fn(),
  subscribeAgentAwarenessRegistrationStatus: () => () => {},
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: Symbol("preferences"),
  updateMobilePreferencesAtom: Symbol("update"),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({ savedConnectionsById: {} }),
}));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => true }));
vi.mock("../../lib/useNotificationPermissionStatus", () => ({
  useNotificationPermissionStatus: () => ["enabled", vi.fn()],
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <p>{props.children}</p>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { title: string; children?: ReactNode }) => (
    <>
      <h1>{props.title}</h1>
      {props.children}
    </>
  ),
}));
vi.mock("./GoatBotLocalNotificationsSettings", () => ({
  GoatBotLocalNotificationsSettings: () => <section>Bot alerts on this device</section>,
}));
vi.mock("./components/SettingsRow", () => ({ SettingsRow: () => null }));
vi.mock("./components/SettingsSwitchRow", () => ({ SettingsSwitchRow: () => null }));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { children?: ReactNode }) => <section>{props.children}</section>,
}));

import { SettingsNotificationsRouteScreen } from "./SettingsNotificationsRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("without GOAT Connect, Notifications holds the bot alert settings and nothing about an unshipped service", () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<SettingsNotificationsRouteScreen />));

  expect(container.querySelector("h1")?.textContent).toBe("Notifications");
  expect(container.textContent).toContain("Bot alerts on this device");
  expect(container.textContent).not.toMatch(/GOAT Connect|Tailscale|Unavailable/);
  act(() => root.unmount());
});
