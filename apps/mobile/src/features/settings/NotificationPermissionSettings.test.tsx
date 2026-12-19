// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { AsyncResult } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  permission: { granted: false, status: "undetermined", canAskAgain: true } as {
    granted: boolean;
    status: string;
    canAskAgain: boolean;
  },
  getPermissionsAsync: vi.fn(),
  requestPermissionsAsync: vi.fn(),
  scheduleNotificationAsync: vi.fn(async () => "id"),
  setNotificationChannelAsync: vi.fn(async () => null),
  openSettings: vi.fn(async () => undefined),
  alert: vi.fn(),
  update: vi.fn(),
  call: vi.fn(),
  store: new Map<string, string>(),
  preferences: {} as Record<string, unknown>,
  hostState: {} as Record<string, unknown>,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", Version: 18 },
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
  Linking: { openSettings: mocks.openSettings },
  Text: (props: { children?: ReactNode }) => <p>{props.children}</p>,
}));
vi.mock("expo-notifications", () => ({
  getPermissionsAsync: mocks.getPermissionsAsync,
  requestPermissionsAsync: mocks.requestPermissionsAsync,
  scheduleNotificationAsync: mocks.scheduleNotificationAsync,
  setNotificationChannelAsync: mocks.setNotificationChannelAsync,
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../components/ui/Dialog", () => ({ alert: mocks.alert }));
vi.mock("../../lib/runtime", async () => {
  const Effect = await import("effect/Effect");
  return { runtime: { runPromise: (effect: never) => Effect.runPromise(effect) } };
});
vi.mock("../../persistence/namespaced-secure-store", () => ({
  secureStore: {
    getItem: async (key: string) => mocks.store.get(key) ?? null,
    setItem: async (key: string, value: string) => void mocks.store.set(key, value),
  },
}));
vi.mock("../agent-awareness/pushChannelsReady", () => ({ pushChannelsReadyWithin: async () => true }));
vi.mock("../agent-awareness/hostNotificationSettingsReader", () => ({
  callGoat2NotificationsCommand: {},
}));
vi.mock("../../state/hostNotificationSettingsReader", () => ({
  callGoat2NotificationsCommand: {},
}));
vi.mock("@goat2/client-runtime/state/runtime", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  createEnvironmentCommand: () => ({}),
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: "preferences",
  updateMobilePreferencesAtom: "update-preferences",
  lockScreenPreviewOf: (preferences: AsyncResult.AsyncResult<{ goatBotLockScreenPreview?: string }, unknown>) =>
    AsyncResult.isSuccess(preferences) && preferences.value.goatBotLockScreenPreview === "full" ? "full" : "safe_generic",
}));
vi.mock("../../state/goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: "home" }));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => (atom === "preferences" ? AsyncResult.success(mocks.preferences) : null),
  useAtomSet: () => mocks.update,
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    environments: [{ environmentId: "env", connection: { phase: "connected" } }],
    presentationById: new Map([["env", { connection: { phase: "connected" } }]]),
  }),
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.call }));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title: string; children?: ReactNode }) => (
    <section>
      <h2>{props.title}</h2>
      {props.children}
    </section>
  ),
}));
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: (props: { label: string; value?: string; onPress?: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
      {props.value ? " | " + props.value : ""}
    </button>
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: { label: string; value: boolean; onValueChange: (value: boolean) => void }) => (
    <label>
      <input type="checkbox" checked={props.value} onChange={(event) => props.onValueChange(event.target.checked)} />
      {props.label}
    </label>
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: (props: { label: string; onPress: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

import { GoatBotLocalNotificationsSettings } from "./GoatBotLocalNotificationsSettings";
import { HostNotificationSettingsSection } from "./HostNotificationSettingsSection";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const HOST_SETTINGS = {
  turnCompleteMode: "off",
  phoneOnlyWhenAway: true,
  awayAfterSecs: 60,
  heldEscalationSecs: 30,
  muteExemptNeedsYou: true,
};

let container: HTMLDivElement;
let root: Root;

async function flush() {
  for (let i = 0; i < 20; i++) await act(async () => undefined);
}

async function render(node: ReactNode) {
  container = document.createElement("div");
  root = createRoot(container);
  await act(async () => root.render(node));
  await flush();
}

function button(text: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((element) => element.textContent?.startsWith(text));
  if (!found) throw new Error("no button " + text + " in: " + container.textContent);
  return found;
}

beforeEach(() => {
  mocks.permission = { granted: false, status: "undetermined", canAskAgain: true };
  mocks.store.clear();
  mocks.preferences = {};
  mocks.update.mockClear();
  mocks.getPermissionsAsync.mockReset().mockImplementation(async () => ({ ...mocks.permission }));
  mocks.requestPermissionsAsync.mockReset().mockImplementation(async () => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    return { ...mocks.permission };
  });
  mocks.scheduleNotificationAsync.mockClear();
  mocks.alert.mockClear();
  mocks.openSettings.mockClear();
  // The computer: get returns what it holds, update replaces the notification settings and echoes them.
  mocks.hostState = { ...HOST_SETTINGS };
  mocks.call
    .mockReset()
    .mockImplementation(async ({ input }: { input: { method: string; payload?: { notifications?: Record<string, unknown> } } }) => {
      if (input.method.endsWith(".get")) {
        return AsyncResult.success({ ok: true, notifications: mocks.hostState, goatBotAlerts: "needs_you", canWrite: true });
      }
      mocks.hostState = { ...(input.payload?.notifications ?? mocks.hostState) };
      return AsyncResult.success({ ok: true, notifications: mocks.hostState, goatBotAlerts: "needs_you" });
    });
});

afterEach(() => {
  act(() => root.unmount());
});

describe("Settings › Notifications › bot alerts on this device", () => {
  it("before the phone ever asked, offers to allow notifications instead of sending the person to system settings", async () => {
    await render(<GoatBotLocalNotificationsSettings />);
    expect(container.textContent).not.toContain("Notifications are off in system settings");
    await act(async () => button("Allow notifications").click());
    await flush();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
    expect(mocks.openSettings).not.toHaveBeenCalled();
  });

  it("after the person turned them off, points to system settings", async () => {
    mocks.permission = { granted: false, status: "denied", canAskAgain: false };
    await render(<GoatBotLocalNotificationsSettings />);
    await act(async () => button("Open system notification settings").click());
    expect(mocks.openSettings).toHaveBeenCalledTimes(1);
    expect(container.textContent).not.toContain("Allow notifications");
  });

  it("with notifications allowed, sends a test notification on request", async () => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    await render(<GoatBotLocalNotificationsSettings />);
    await act(async () => button("Send test notification").click());
    await flush();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({ title: "GOAT test notification" }),
        trigger: null,
      }),
    );
    expect(container.textContent).toContain("Test notification sent");
  });
});

describe("Settings › Notifications › delivery from the computer", () => {
  it("turning on finished-turn alerts asks for OS permission when the phone never asked", async () => {
    await render(<HostNotificationSettingsSection />);
    await act(async () => button("Always").click());
    await flush();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
  });

  it("does not ask again once the person answered", async () => {
    mocks.permission = { granted: false, status: "denied", canAskAgain: false };
    await render(<HostNotificationSettingsSection />);
    await act(async () => button("Always").click());
    await flush();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
  });
});

function toggle(text: string): HTMLInputElement {
  const label = [...container.querySelectorAll("label")].find((element) => element.textContent === text);
  const input = label?.querySelector("input");
  if (!input) throw new Error("no switch " + text + " in: " + container.textContent);
  return input;
}

describe("Settings › Notifications › delivery keeps the agent scope", () => {
  it("a later save in this section keeps the scope the computer holds, not the copy it read on open", async () => {
    await render(<HostNotificationSettingsSection />);
    // "Alerts from agents" saved Only my agents after this section read its settings.
    mocks.hostState = { ...mocks.hostState, agentScope: "owned_agents_only" };
    await act(async () => button("Always").click());
    await flush();
    expect(mocks.hostState).toMatchObject({ turnCompleteMode: "always", agentScope: "owned_agents_only" });
  });
});

describe("Settings › Notifications › lock screen privacy", () => {
  it("hides message content on the lock screen by default and lets the person show previews on this device", async () => {
    await render(<GoatBotLocalNotificationsSettings />);
    expect(toggle("Hide message content on lock screen").checked).toBe(true);
    await act(async () => toggle("Hide message content on lock screen").click());
    expect(mocks.update).toHaveBeenCalledWith({ goatBotLockScreenPreview: "full" });
  });

  it("shows the switch off once this device chose full previews, and turning it on hides content again", async () => {
    mocks.preferences = { goatBotLockScreenPreview: "full" };
    await render(<GoatBotLocalNotificationsSettings />);
    expect(toggle("Hide message content on lock screen").checked).toBe(false);
    await act(async () => toggle("Hide message content on lock screen").click());
    expect(mocks.update).toHaveBeenCalledWith({ goatBotLockScreenPreview: "safe_generic" });
  });
});

describe("Settings › Notifications › alerts from agents", () => {
  it("saves Only my agents on the computer over its latest settings, changing nothing else", async () => {
    await render(<GoatBotLocalNotificationsSettings />);
    expect(container.textContent).toContain("Alerts from agents");
    mocks.call.mockClear();
    await act(async () => button("Only my agents").click());
    await flush();
    const methods = mocks.call.mock.calls.map(([arg]) => (arg as { input: { method: string } }).input.method);
    expect(methods).toEqual(["goat2.notifications.get", "goat2.notifications.update", "goat2.notifications.get"]);
    expect(mocks.call).toHaveBeenCalledWith({
      environmentId: "env",
      input: {
        method: "goat2.notifications.update",
        payload: { notifications: { ...HOST_SETTINGS, agentScope: "owned_agents_only" } },
      },
    });
    expect(mocks.hostState).toEqual({ ...HOST_SETTINGS, agentScope: "owned_agents_only" });
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("says the computer needs an update when it acknowledges the choice but does not keep it", async () => {
    // An older computer echoes the request but drops the key it does not know.
    mocks.call.mockImplementation(
      async ({ input }: { input: { method: string; payload?: { notifications?: unknown } } }) =>
        AsyncResult.success(
          input.method.endsWith(".get")
            ? { ok: true, notifications: HOST_SETTINGS, goatBotAlerts: "needs_you", canWrite: true }
            : { ok: true, notifications: input.payload?.notifications, goatBotAlerts: "needs_you" },
        ),
    );
    await render(<GoatBotLocalNotificationsSettings />);
    await act(async () => button("Only my agents").click());
    await flush();
    expect(container.textContent).toContain("Update this computer to choose which agents alert you.");
  });
});
