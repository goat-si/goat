import { DEFAULT_SERVER_SETTINGS, type ServerSettingsPatch } from "@goat2/contracts";
import type { AgentToolListing } from "@goat2/contracts/agentSurface/listing";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { ReactNode } from "react";
import { useSyncExternalStore, act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const { Children, mocks } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => children,
  mocks: {
    revision: 0,
    listeners: new Set<() => void>(),
    branchNaming: { onChange: (_patch: ServerSettingsPatch) => {} },
    updateSettings: vi.fn(),
    alert: vi.fn(),
    targets: [] as ReturnType<typeof environment>[],
    projectSelected: false,
  },
}));

vi.mock("react-native", () => ({
  View: ({
    children,
    testID,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
  }) => (
    <div data-testid={testID} aria-label={accessibilityLabel}>
      {children}
    </div>
  ),
  Alert: { alert: mocks.alert },
  Pressable: ({
    children,
    disabled,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    disabled?: boolean;
    onPress: () => void;
    accessibilityLabel?: string;
  }) => (
    <button disabled={disabled} onClick={onPress} aria-label={accessibilityLabel}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/ListRowLayout", () => ({
  ListRowLayout: ({
    label,
    description,
    detail,
  }: {
    label: string;
    description?: string;
    detail?: string;
  }) => (
    <div>
      <span>{label}</span>
      {detail ? <span>{detail}</span> : null}
      {description ? <span>{description}</span> : null}
    </div>
  ),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => AsyncResult.success({}),
  useAtomSet: () => () => {},
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: {},
  updateMobilePreferencesAtom: {},
}));
vi.mock("./components/AutoSettleDaysField", () => ({ AutoSettleDaysField: () => null }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  useEnvironmentsWithScope: () => new Set(mocks.targets.map((target) => target.environmentId)),
}));
vi.mock("../../state/server", () => ({ serverEnvironment: { updateSettings: {} } }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => mocks.updateSettings,
}));
vi.mock("../threads/thread-settings-options", () => ({ RUNTIME_MODE_CHOICES: [] }));
vi.mock("../../components/ui/ScreenScrollView", () => ({ ScreenScrollView: Children }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: Children,
  AppTextInput: ({
    value,
    onChangeText,
    editable,
    accessibilityLabel,
  }: {
    value: string;
    onChangeText: (value: string) => void;
    editable: boolean;
    accessibilityLabel: string;
  }) => (
    <input
      aria-label={accessibilityLabel}
      value={value}
      disabled={!editable}
      onChange={(event) => onChangeText(event.target.value)}
    />
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({
    label,
    disabled,
    onPress,
  }: {
    label: string;
    disabled?: boolean;
    onPress: () => void;
  }) => (
    <button disabled={disabled} onClick={onPress}>
      {label}
    </button>
  ),
}));
vi.mock("./components/SettingsScreen", () => ({ SettingsScreen: Children }));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  AndroidSettingsEnvironmentFilter: () => null,
  SettingsEnvironmentFilterHeader: () => null,
}));
vi.mock("./components/DatabaseStorageNotice", () => ({ DatabaseStorageNotice: () => null }));
// Read-only and tested on its own (remoteLiveAccess/RemoteLiveAccessSection.test.tsx).
vi.mock("./remoteLiveAccess/RemoteLiveAccessSection", () => ({ RemoteLiveAccessSection: () => null }));
vi.mock("./components/SettingsSection", () => ({ SettingsSection: Children }));
vi.mock("./components/SettingsMotion", () => ({
  SettingsDisclosure: ({
    label,
    description,
    detail,
    expanded,
    onToggle,
    children,
  }: {
    label?: string;
    description?: string;
    detail?: string;
    expanded: boolean;
    onToggle: () => void;
    children?: ReactNode;
  }) => (
    <div>
      <button type="button" aria-expanded={expanded} onClick={onToggle}>
        {[label, detail, description].filter(Boolean).join(" · ")}
      </button>
      {expanded ? children : null}
    </div>
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: ({
    label,
    selected,
    disabled,
    onPress,
  }: {
    label: string;
    selected: boolean;
    disabled?: boolean;
    onPress: () => void;
  }) => (
    <button aria-pressed={selected} disabled={disabled} onClick={onPress}>
      {label}
    </button>
  ),
}));
vi.mock("./components/StandingInstructionsSettings", () => ({
  StandingInstructionsSettings: () => null,
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: ({
    label,
    subtitle,
    value,
    disabled,
    onValueChange,
  }: {
    label: string;
    subtitle?: string;
    value: boolean | null;
    disabled?: boolean;
    onValueChange: (value: boolean) => void;
  }) => (
    <button
      role="switch"
      aria-checked={value ?? "mixed"}
      aria-description={subtitle}
      disabled={disabled}
      onClick={() => onValueChange(!value)}
    >
      {label}
    </button>
  ),
}));
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: ({ label, onPress }: { label: string; onPress?: () => void }) =>
    onPress ? <button onClick={onPress}>{label}</button> : null,
}));
vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: ({ label, onPress }: { label: string; onPress: () => void }) => (
    <button onClick={onPress}>{label}</button>
  ),
}));
vi.mock("./components/BranchNamingSettings", () => ({
  BranchNamingSettings: (props: { onChange: (patch: ServerSettingsPatch) => void }) => {
    mocks.branchNaming.onChange = props.onChange;
    return null;
  },
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => {
    useSyncExternalStore(
      (listener) => {
        mocks.listeners.add(listener);
        return () => mocks.listeners.delete(listener);
      },
      () => mocks.revision,
    );
    return {
      selectedTargets: mocks.targets,
      projectGroups: [
        {
          key: "project",
          label: "Project",
          members: mocks.targets.map((target) => ({
            project: { environmentId: target.environmentId, id: "project" },
          })),
        },
      ],
      selectedProjectKey: mocks.projectSelected ? "project" : null,
    };
  },
}));

import {
  SettingsEnvironmentAgentBehaviorRouteScreen,
  SettingsEnvironmentMaintenanceRouteScreen,
  SettingsEnvironmentSourceControlRouteScreen,
} from "./SettingsServerControlsRouteScreen";

function environment(environmentId: string, label: string) {
  return {
    environmentId,
    label,
    connection: { phase: "connected" },
    serverConfig: {
      settings: {
        ...DEFAULT_SERVER_SETTINGS,
        defaultAutoPull: false,
        sidebarAutoSettleOnMerge: false,
      },
      environment: {
        capabilities: { projectSettingsOverrides: true, threadAutoSettlement: true },
      },
      observability: {},
    },
  };
}

function render(element: ReactNode) {
  mocks.revision++;
  for (const listener of mocks.listeners) listener();
  root.render(element);
}
let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  root = createRoot(container);
  mocks.targets = [environment("local", "Local")];
  mocks.projectSelected = false;
  mocks.alert.mockReset();
  mocks.updateSettings.mockReset();
  mocks.updateSettings.mockResolvedValue(AsyncResult.success(undefined));
});

afterEach(() => {
  act(() => root.unmount());
});

describe("maintenance automatic server updates", () => {
  const automaticUpdates = () => button("Automatic server updates");

  it("disables the switch until the server advertises the capability", () => {
    act(() => render(<SettingsEnvironmentMaintenanceRouteScreen />));
    expect(automaticUpdates().disabled).toBe(true);
    expect(automaticUpdates().getAttribute("aria-description")).toBe(
      "Update this server to change this setting.",
    );

    mocks.targets = mocks.targets.map((target) => ({
      ...target,
      serverConfig: {
        ...target.serverConfig,
        environment: {
          capabilities: {
            ...target.serverConfig.environment.capabilities,
            automaticServerUpdates: true,
          },
        },
      },
    }));
    act(() => render(<SettingsEnvironmentMaintenanceRouteScreen />));
    expect(automaticUpdates().disabled).toBe(false);
    expect(automaticUpdates().getAttribute("aria-description")).toBe(
      "When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back.",
    );
  });
});

describe("SettingsServerControlsRouteScreen", () => {
  it("validates and adds a browser host on the selected environment", async () => {
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Host to block"]');
    if (!input) throw new Error("Missing host input");
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (!setValue) throw new Error("Missing input value setter");
    act(() => {
      setValue.call(input, "https://example.com/path");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => button("Add host").click());
    expect(mocks.updateSettings).not.toHaveBeenCalled();
    act(() => {
      setValue.call(input, " Example.COM. ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => button("Add host").click());
    expect(mocks.updateSettings).toHaveBeenCalledExactlyOnceWith({
      environmentId: "local",
      input: { patch: { blockedBrowserHosts: ["example.com"] } },
    });
  });

  it("removes a blocked host on the selected environment and disables project edits", async () => {
    const target = mocks.targets[0]!;
    target.serverConfig.settings.blockedBrowserHosts = ["example.com"];
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    await act(async () => button("Remove").click());
    expect(mocks.updateSettings).toHaveBeenCalledExactlyOnceWith({
      environmentId: "local",
      input: { patch: { blockedBrowserHosts: [] } },
    });
    mocks.projectSelected = true;
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    expect(button("Remove").disabled).toBe(true);
  });

  it("shows blocked hosts as unsupported on a computer that does not enforce them", () => {
    mocks.targets = mocks.targets.map((target) => ({
      ...target,
      serverConfig: {
        ...target.serverConfig,
        settings: { ...target.serverConfig.settings, blockedBrowserHosts: [] },
        environment: {
          ...target.serverConfig.environment,
          capabilities: {
            ...target.serverConfig.environment.capabilities,
            blockedBrowserHosts: false,
          },
        },
      },
    }));
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    expect(container.querySelector('input[aria-label="Host to block"]')).toBeNull();
    expect(container.textContent).toContain(
      "This computer does not block browser hosts for agents yet.",
    );
  });

  it("writes the GOAT tool listing to the environment and keeps it environment-wide", async () => {
    const shippedDefault = DEFAULT_SERVER_SETTINGS.agentToolListing;
    const other: AgentToolListing = shippedDefault === "core" ? "full" : "core";
    const choice = (listing: AgentToolListing) =>
      buttonStartingWith(listing === "core" ? "Core" : "All tools");
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    expect(choice(shippedDefault).getAttribute("aria-pressed")).toBe("true");
    expect(choice(shippedDefault).textContent).toContain("(default)");

    await act(async () => choice(other).click());
    expect(mocks.updateSettings).toHaveBeenCalledExactlyOnceWith({
      environmentId: "local",
      input: { patch: { agentToolListing: other } },
    });

    // A project has no override for this key, so the choice is not offered there.
    mocks.projectSelected = true;
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    expect(choice(other).disabled).toBe(true);
  });

  it("sends a draft saved during a pending write once that write settles", async () => {
    const pending = Promise.withResolvers<AsyncResult.Success<void>>();
    mocks.updateSettings.mockReturnValueOnce(pending.promise);
    act(() => render(<SettingsEnvironmentSourceControlRouteScreen />));

    act(() => mocks.branchNaming.onChange({ branchNamingMode: "custom" }));
    act(() => mocks.branchNaming.onChange({ branchNameInstructions: "Use issue IDs." }));
    expect(mocks.updateSettings).toHaveBeenCalledOnce();

    await act(async () => pending.resolve(AsyncResult.success(undefined)));

    expect(mocks.updateSettings).toHaveBeenCalledTimes(2);
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({
      environmentId: "local",
      input: {
        patch: { branchNamingMode: "custom", branchNameInstructions: "Use issue IDs." },
      },
    });
  });
});

function button(label: string) {
  const result = Array.from(container.querySelectorAll("button")).find(
    (element) => element.textContent === label || element.getAttribute("aria-label") === label,
  );
  if (!result) throw new Error(`Missing button: ${label}`);
  return result;
}

function buttonStartingWith(label: string) {
  const result = Array.from(container.querySelectorAll("button")).find((element) =>
    element.textContent?.startsWith(label),
  );
  if (!result) throw new Error(`Missing button: ${label}`);
  return result;
}

it("shows strict input guards read-only with live host value and desktop-app note, and no typed-text retention (#6753)", () => {
  act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
  const switches = Array.from(container.querySelectorAll("button")).filter((element) =>
    element.textContent?.startsWith("Strict input guards"),
  );
  expect(switches).toHaveLength(0);
  const row = container.querySelector('[data-testid="strict-input-guards-row"]');
  expect(row).not.toBeNull();
  expect(row?.textContent).toContain("Strict input guards");
  expect(row?.textContent).toContain("Off");
  expect(row?.textContent).toContain("host desktop app");
  expect(container.textContent).not.toContain("Keep typed text");

  // Updating the host value reflects On immediately without any write from mobile.
  mocks.targets[0]!.serverConfig.settings.cuaStrictInputGuards = true;
  act(() => {
    mocks.revision += 1;
    for (const listener of mocks.listeners) listener();
  });
  expect(row?.textContent).toContain("On");
  expect(mocks.updateSettings).not.toHaveBeenCalled();

  // Mixed host values across multiple environments show Mixed read-only.
  const second = environment("remote", "Remote");
  second.serverConfig.settings.cuaStrictInputGuards = false;
  mocks.targets = [mocks.targets[0]!, second];
  act(() => {
    mocks.revision += 1;
    for (const listener of mocks.listeners) listener();
  });
  expect(row?.textContent).toContain("Mixed");
  expect(mocks.updateSettings).not.toHaveBeenCalled();
});

it("says why an allowed app could not be removed, and removes it when pressed again (#3556)", async () => {
  mocks.targets[0]!.serverConfig.settings.cuaAllowedApps = ["Safari"];
  mocks.updateSettings
    .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Local is not connected."))))
    .mockResolvedValueOnce(AsyncResult.success(undefined));
  act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
  await act(async () => button("Remove Safari").click());
  expect(mocks.alert).toHaveBeenCalledExactlyOnceWith(
    "Could not remove the app",
    "Local: Local is not connected.",
  );
  await act(async () => button("Remove Safari").click());
  expect(mocks.updateSettings).toHaveBeenCalledTimes(2);
  expect(mocks.updateSettings).toHaveBeenLastCalledWith({
    environmentId: "local",
    input: { app: "Safari" },
  });
  expect(mocks.alert).toHaveBeenCalledOnce();
});

it.each([
  ["a failure that isn't an Error", Cause.fail({ reason: "internal" })],
  ["an Error with no message", Cause.fail(new Error(""))],
  ["a defect", Cause.die(new Error("boom: unexpected internal state"))],
] as ReadonlyArray<readonly [string, Cause.Cause<unknown>]>)(
  "says the change was not saved when removing an allowed app fails with %s (#3556)",
  async (_case, cause) => {
    mocks.targets[0]!.serverConfig.settings.cuaAllowedApps = ["Safari"];
    mocks.updateSettings.mockResolvedValueOnce(AsyncResult.failure(cause));
    act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
    await act(async () => button("Remove Safari").click());
    expect(mocks.alert).toHaveBeenCalledExactlyOnceWith(
      "Could not remove the app",
      "Local: The change was not saved. Try again.",
    );
  },
);

it("says the reason a failure gives as plain text when removing an allowed app (#3556)", async () => {
  mocks.targets[0]!.serverConfig.settings.cuaAllowedApps = ["Safari"];
  mocks.updateSettings.mockResolvedValueOnce(AsyncResult.failure(Cause.fail("Local is busy.")));
  act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
  await act(async () => button("Remove Safari").click());
  expect(mocks.alert).toHaveBeenCalledExactlyOnceWith(
    "Could not remove the app",
    "Local: Local is busy.",
  );
});

it("collapses built-in skill choices behind a 1-line disclosure in project scope and renders compact switches in environment scope", () => {
  mocks.targets = mocks.targets.map((target) => ({
    ...target,
    serverConfig: {
      ...target.serverConfig,
      environment: {
        ...target.serverConfig.environment,
        capabilities: {
          ...target.serverConfig.environment.capabilities,
          builtInSkills: ["goat-discipline", "goat-docs"],
        },
      },
    },
  }));
  act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
  const disciplineSwitch = buttonStartingWith("Development discipline skill");
  expect(disciplineSwitch.getAttribute("role")).toBe("switch");
  expect(disciplineSwitch.getAttribute("aria-description")).toBe(
    "$goat-discipline · Code-change guidance",
  );

  mocks.projectSelected = true;
  act(() => render(<SettingsEnvironmentAgentBehaviorRouteScreen />));
  const disclosure = buttonStartingWith("Development discipline skill");
  expect(disclosure.getAttribute("aria-expanded")).toBe("false");
  expect(disclosure.textContent).toContain("Inherit");
  expect(container.textContent).not.toContain("Follow the environment.");

  act(() => disclosure.click());
  expect(disclosure.getAttribute("aria-expanded")).toBe("true");
  expect(buttonStartingWith("Inherit")).toBeTruthy();
  expect(buttonStartingWith("On")).toBeTruthy();
  expect(buttonStartingWith("Off")).toBeTruthy();
});
