// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android" },
  isFocused: true,
  navigation: { navigate: vi.fn() },
  selectTab: vi.fn(),
  openSettings: vi.fn(),
  openMobileMediaStudio: vi.fn(),
  setMobilePreviewDemoState: vi.fn(),
  workspace: {
    environments: [] as Array<{
      readonly id?: string;
      readonly environmentId: string;
      readonly environmentLabel?: string;
      readonly connectionState: string;
    }>,
  },
  fleetUi: {
    selectedEnvironmentId: null as string | null,
  },
  fleetMachines: [] as Array<{
    readonly environmentId: string;
    readonly label: string;
    readonly status: "online" | "offline" | "connecting" | "sleeping" | "switched_off" | "error";
    readonly waitingCount: number;
    readonly runningCount: number;
  }>,
  demo: {
    enabled: false,
    empty: false,
    accountMenuOpen: false,
    librarySegment: "memory" as const,
    nowCards: [],
    bots: [],
    inbox: [],
    threads: [],
    openPrCount: 0,
    machineCount: 0,
    onlineMachineCount: 0,
    accountName: "",
    accountEmail: "",
  },
}));

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  StyleSheet: { absoluteFill: { position: "absolute", top: 0, right: 0, bottom: 0, left: 0 } },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="account-menu-modal">{props.children}</div> : null,
  View: (props: {
    className?: string;
    children?: ReactNode;
    testID?: string;
    accessibilityViewIsModal?: boolean;
  }) => (
    <div
      className={props.className}
      data-testid={props.testID}
      data-accessibility-view-is-modal={props.accessibilityViewIsModal ? "true" : undefined}
    >
      {props.children}
    </div>
  ),
  Pressable: (props: {
    className?: string;
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    accessibilityState?: { disabled?: boolean; selected?: boolean };
    accessibilityValue?: { text?: string };
    disabled?: boolean;
    hitSlop?: number;
    onPress?: (event: { stopPropagation: () => void }) => void;
  }) => {
    if (!props.accessibilityRole) {
      return (
        <div
          data-testid={props.testID}
          data-pressable-wrapper="true"
          aria-label={props.accessibilityLabel}
          onClick={(event) => {
            if (props.disabled) return;
            props.onPress?.({ stopPropagation: () => event.stopPropagation() });
          }}
        >
          {props.children}
        </div>
      );
    }
    return (
      <button
        className={props.className}
        type="button"
        data-testid={props.testID}
        data-hit-slop={props.hitSlop}
        aria-label={props.accessibilityLabel}
        role={props.accessibilityRole}
        aria-disabled={props.accessibilityState?.disabled ? "true" : undefined}
        data-accessibility-value={props.accessibilityValue?.text}
        disabled={props.disabled}
        onClick={(event) => {
          if (props.disabled) return;
          props.onPress?.({ stopPropagation: () => event.stopPropagation() });
        }}
      >
        {props.children}
      </button>
    );
  },
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => mocks.navigation,
  useIsFocused: () => mocks.isFocused,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 44, right: 0, bottom: 34, left: 0 }),
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));

vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));

vi.mock("../../i18n/I18nProvider", async () => {
  const { fallbackTranslate } = await import("../../i18n/safeGT");
  return {
    useSafeGT: () => fallbackTranslate,
  };
});

vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => mocks.workspace,
}));

vi.mock("../fleet/fleetModel", () => ({
  useFleetUiState: () => mocks.fleetUi,
}));

vi.mock("../../state/use-fleet-machine-counts", () => ({
  useFleetMachineCountsForEnvironments: (
    environments: ReadonlyArray<{ readonly connectionState?: string; readonly isEnabled?: boolean }>,
  ) => {
    const pairedTotal = environments.length;
    const pairedOnline = environments.filter(
      (env) => env.isEnabled !== false && env.connectionState === "connected",
    ).length;
    const fleetTotal = Math.max(pairedTotal, mocks.fleetMachines.length);
    const fleetOnline =
      mocks.fleetMachines.length > 0
        ? mocks.fleetMachines.filter((machine) => machine.status === "online").length
        : pairedOnline;
    return { pairedTotal, pairedOnline, fleetTotal, fleetOnline };
  },
}));

vi.mock("../showcase/mobilePreviewDemo", () => ({
  useMobilePreviewDemoState: () => mocks.demo,
  setMobilePreviewDemoState: mocks.setMobilePreviewDemoState,
}));

vi.mock("../media-gen/events", () => ({
  openMobileMediaStudio: mocks.openMobileMediaStudio,
}));

vi.mock("../settings/settings-navigation", () => ({
  openSettings: mocks.openSettings,
}));

vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => mocks.selectTab,
}));

const { AccountAvatarButton, AccountMenuPopover } = await import("./AccountMenuPopover");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("keeps the 38pt avatar at the leading edge inside a full iOS and Android button", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const onPress = vi.fn();
  try {
    act(() => root.render(<AccountAvatarButton onPress={onPress} />));
    const button = host.querySelector<HTMLButtonElement>('button[aria-label="Account menu"]')!;
    expect([...button.classList]).toEqual(
      expect.arrayContaining(["size-[44px]", "android:size-[48px]", "items-start", "justify-center"]),
    );
    expect(button.firstElementChild?.classList.contains("size-[38px]")).toBe(true);
    expect(button.textContent).toBe("G");
    act(() => button.click());
    expect(onPress).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
  }
});

// Owner report IMG_1048 (iPad, iPadOS 26 Liquid Glass): the root header's custom bar item drew the
// 38pt avatar flush left in a 44pt frame, so UIKit's glass capsule showed a white crescent on its
// right and the bar clipped the circle's top and bottom flat.
it("centers a smaller avatar in a square frame for the native iOS header", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const onPress = vi.fn();
  try {
    act(() => root.render(<AccountAvatarButton variant="nativeHeader" onPress={onPress} />));
    const button = host.querySelector<HTMLButtonElement>('button[aria-label="Account menu"]')!;
    const classes = [...button.classList];
    expect(classes).toEqual(
      expect.arrayContaining(["size-[36px]", "items-center", "justify-center", "rounded-full"]),
    );
    expect(classes).not.toContain("items-start");
    expect(classes.some((name) => name.startsWith("android:"))).toBe(false);
    // 36 + 2 x 4 asks for a 44pt target. The native bar item wraps the 36pt frame, so whether the
    // outer 4pt reach the button is a device fact: the PR's iPad simulator check taps it.
    expect(button.dataset.hitSlop).toBe("4");
    const circle = button.firstElementChild!;
    expect([...circle.classList]).toEqual(
      expect.arrayContaining(["size-[34px]", "items-center", "justify-center", "rounded-full"]),
    );
    expect(button.textContent).toBe("G");
    act(() => button.click());
    expect(onPress).toHaveBeenCalledOnce();
  } finally {
    act(() => root.unmount());
  }
});

function renderPopover(props: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly openPrCount?: number;
}) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(<AccountMenuPopover {...props} />);
  });
  return {
    host,
    unmount: () => {
      act(() => {
        root.unmount();
      });
    },
  };
}

function findButtonByLabelPrefix(host: HTMLElement, prefix: string): HTMLButtonElement | null {
  const buttons = Array.from(host.querySelectorAll("button"));
  return (
    buttons.find((button) => {
      const label = button.getAttribute("aria-label") ?? "";
      return label === prefix || label.startsWith(`${prefix}.`) || label.startsWith(`${prefix} —`);
    }) ?? null
  );
}

describe("AccountMenuPopover", () => {
  beforeEach(() => {
    mocks.platform.OS = "ios";
    mocks.isFocused = true;
    mocks.navigation.navigate.mockReset();
    mocks.selectTab.mockReset();
    mocks.openSettings.mockReset();
    mocks.openMobileMediaStudio.mockReset();
    mocks.setMobilePreviewDemoState.mockReset();
    mocks.workspace.environments = [];
    mocks.fleetUi.selectedEnvironmentId = null;
    mocks.fleetMachines = [];
    mocks.demo = {
      enabled: false,
      empty: false,
      accountMenuOpen: false,
      librarySegment: "memory",
      nowCards: [],
      bots: [],
      inbox: [],
      threads: [],
      openPrCount: 0,
      machineCount: 0,
      onlineMachineCount: 0,
      accountName: "",
      accountEmail: "",
    };
  });

  it("renders nothing when closed and demo menu is closed", () => {
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: false, onClose });

    expect(host.innerHTML).toBe("");
    unmount();
  });

  it("renders clean workspace header and live paired host counts without Unavailable stubs", () => {
    mocks.workspace.environments = [
      { id: "env-1", environmentId: "env-1", connectionState: "connected" },
      { id: "env-2", environmentId: "env-2", connectionState: "disconnected" },
    ];
    mocks.fleetMachines = [
      { environmentId: "env-1", label: "Mac Studio", status: "online", waitingCount: 0, runningCount: 0 },
      { environmentId: "env-2", label: "Mac mini", status: "offline", waitingCount: 0, runningCount: 0 },
    ];
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose, openPrCount: 2 });

    const text = host.textContent ?? "";
    expect(text).toContain("GOAT");
    expect(text).not.toContain("Unavailable");
    expect(text).toContain("1 of 2 paired hosts online");
    expect(text).not.toContain("jun@lidgeai.com");
    expect(text).not.toContain("Jun Kim");

    unmount();
  });

  it("distinguishes 1 paired Hub from 21 relayed fleet machines (19 online) without conflating wording", () => {
    mocks.workspace.environments = [
      { id: "hub-1", environmentId: "hub-1", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.fleetMachines = Array.from({ length: 21 }, (_, index) => ({
      environmentId: index === 0 ? "hub-1" : `remote:hub-1:peer-${index}`,
      label: index === 0 ? "Mac Studio" : `Peer ${index}`,
      status: index < 19 ? "online" : "offline",
      waitingCount: 0,
      runningCount: 0,
    }));
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const text = host.textContent ?? "";
    expect(text).toContain("19 of 21 fleet machines online");
    expect(text).not.toContain("1 of 1 machines online");

    const hostsButton = findButtonByLabelPrefix(host, "Paired hosts");
    expect(hostsButton).not.toBeNull();
    expect(hostsButton?.textContent).toContain("1");
    expect(hostsButton?.getAttribute("data-accessibility-value")).toBe("1");

    unmount();
  });

  it("renders no-hosts-paired state when workspace has zero environments", () => {
    mocks.workspace.environments = [];
    mocks.fleetUi.selectedEnvironmentId = null;
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const text = host.textContent ?? "";
    expect(text).toContain("No hosts paired");
    expect(text).not.toContain("Unavailable");
    expect(findButtonByLabelPrefix(host, "Media Studio")).toBeNull();

    unmount();
  });

  it("preserves demo header when preview demo mode is enabled", () => {
    mocks.demo = {
      ...mocks.demo,
      enabled: true,
      accountName: "Jun Kim",
      accountEmail: "jun@lidgeai.com",
      machineCount: 4,
      onlineMachineCount: 3,
      openPrCount: 3,
    };
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const text = host.textContent ?? "";
    expect(text).toContain("Jun Kim");
    expect(text).toContain("jun@lidgeai.com · 4 machines");

    unmount();
  });

  it("hides unshipped Help and Sign out rows instead of rendering dead Unavailable stubs", () => {
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    expect(findButtonByLabelPrefix(host, "Help")).toBeNull();
    expect(findButtonByLabelPrefix(host, "Sign out")).toBeNull();

    unmount();
  });

  it("keeps all working rows enabled and navigates cleanly on click (iOS)", () => {
    mocks.workspace.environments = [{ id: "env-1", environmentId: "env-1", connectionState: "connected" }];
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose, openPrCount: 5 });

    const machinesButton = findButtonByLabelPrefix(host, "Paired hosts");
    const prsButton = findButtonByLabelPrefix(host, "Pull requests");
    const mediaButton = findButtonByLabelPrefix(host, "Media Studio");
    const usageButton = findButtonByLabelPrefix(host, "Usage");
    const settingsButton = findButtonByLabelPrefix(host, "Settings");
    const pairButton = findButtonByLabelPrefix(host, "Pair a machine");

    for (const button of [machinesButton, prsButton, mediaButton, usageButton, settingsButton, pairButton]) {
      expect(button).not.toBeNull();
      expect(button?.disabled).toBe(false);
      expect(button?.getAttribute("aria-disabled")).toBeNull();
    }

    expect(machinesButton?.textContent).toContain("1");
    expect(prsButton?.textContent).toContain("5");

    act(() => {
      machinesButton?.click();
    });
    expect(mocks.openSettings).toHaveBeenCalledWith(mocks.navigation, "SettingsEnvironments");
    expect(onClose).toHaveBeenCalledTimes(1);

    act(() => {
      prsButton?.click();
    });
    expect(mocks.navigation.navigate).toHaveBeenCalledWith("PullRequests");
    expect(onClose).toHaveBeenCalledTimes(2);

    act(() => {
      mediaButton?.click();
    });
    expect(mocks.openMobileMediaStudio).toHaveBeenCalledWith({ environmentId: "env-1" });
    expect(onClose).toHaveBeenCalledTimes(3);

    act(() => {
      usageButton?.click();
    });
    expect(mocks.openSettings).toHaveBeenCalledWith(mocks.navigation, "SettingsUsage");
    expect(onClose).toHaveBeenCalledTimes(4);

    act(() => {
      settingsButton?.click();
    });
    expect(mocks.selectTab).toHaveBeenCalledWith("settings");
    expect(onClose).toHaveBeenCalledTimes(5);

    act(() => {
      pairButton?.click();
    });
    expect(mocks.openSettings).toHaveBeenCalledWith(mocks.navigation, "SettingsEnvironmentNew");
    expect(onClose).toHaveBeenCalledTimes(6);

    unmount();
  });

  it("opens Media Studio on the selected fleet machine in multi-host setups", () => {
    mocks.workspace.environments = [
      { id: "env-1", environmentId: "env-1", environmentLabel: "Mac Studio", connectionState: "connected" },
      { id: "env-2", environmentId: "env-2", environmentLabel: "Mac mini", connectionState: "connected" },
    ];
    mocks.fleetUi.selectedEnvironmentId = "env-2";
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const mediaButton = findButtonByLabelPrefix(host, "Media Studio");
    expect(mediaButton).not.toBeNull();
    expect(mediaButton?.textContent).toContain("Mac mini");

    act(() => {
      mediaButton?.click();
    });
    expect(mocks.openMobileMediaStudio).toHaveBeenCalledWith({ environmentId: "env-2" });
    expect(onClose).toHaveBeenCalledTimes(1);

    unmount();
  });

  it("requires explicit machine selection for Media Studio when multiple machines exist and none is selected", () => {
    mocks.workspace.environments = [
      { id: "env-1", environmentId: "env-1", environmentLabel: "Mac Studio", connectionState: "connected" },
      { id: "env-2", environmentId: "env-2", environmentLabel: "Mac mini", connectionState: "connected" },
    ];
    mocks.fleetUi.selectedEnvironmentId = null;
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const mediaButton = findButtonByLabelPrefix(host, "Media Studio");
    expect(mediaButton).not.toBeNull();

    act(() => {
      mediaButton?.click();
    });
    // Must NOT silently open env-1! Shows inline machine chooser instead.
    expect(mocks.openMobileMediaStudio).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="account-menu-media-machine-picker"]')).not.toBeNull();

    const macMiniButton = findButtonByLabelPrefix(host, "Mac mini");
    expect(macMiniButton).not.toBeNull();
    act(() => {
      macMiniButton?.click();
    });
    expect(mocks.openMobileMediaStudio).toHaveBeenCalledWith({ environmentId: "env-2" });
    expect(onClose).toHaveBeenCalledTimes(1);

    unmount();
  });

  it("requires explicit machine selection when selectedEnvironmentId is a remote peer or stale even with one paired host", () => {
    mocks.workspace.environments = [
      { id: "env-1", environmentId: "env-1", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    for (const unmatchedId of ["remote:env-1:peer-mac", "stale-env-99"]) {
      mocks.openMobileMediaStudio.mockReset();
      mocks.fleetUi.selectedEnvironmentId = unmatchedId;
      const onClose = vi.fn();
      const { host, unmount } = renderPopover({ open: true, onClose });

      const mediaButton = findButtonByLabelPrefix(host, "Media Studio");
      expect(mediaButton).not.toBeNull();

      act(() => {
        mediaButton?.click();
      });
      // Must NOT silently fall back to env-1! Demands explicit machine pick.
      expect(mocks.openMobileMediaStudio).not.toHaveBeenCalled();
      expect(onClose).not.toHaveBeenCalled();
      expect(host.querySelector('[data-testid="account-menu-media-machine-picker"]')).not.toBeNull();

      const macStudioButton = findButtonByLabelPrefix(host, "Mac Studio");
      expect(macStudioButton).not.toBeNull();
      act(() => {
        macStudioButton?.click();
      });
      expect(mocks.openMobileMediaStudio).toHaveBeenCalledWith({ environmentId: "env-1" });
      expect(onClose).toHaveBeenCalledTimes(1);

      unmount();
    }
  });

  it("navigates to the Settings stack route on Android when Settings is pressed", () => {
    mocks.platform.OS = "android";
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const settingsButton = findButtonByLabelPrefix(host, "Settings");
    expect(settingsButton).not.toBeNull();
    expect(settingsButton?.disabled).toBe(false);

    act(() => {
      settingsButton?.click();
    });

    expect(mocks.navigation.navigate).toHaveBeenCalledWith("Settings");
    expect(mocks.selectTab).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledTimes(1);

    unmount();
  });

  // Regression: GMOB-02 — iOS AX collapses children inside an accessible Pressable backdrop.
  it("exposes all 5 menu buttons as accessible siblings outside the Close account menu backdrop", () => {
    const onClose = vi.fn();
    const { host, unmount } = renderPopover({ open: true, onClose });

    const modalView = host.querySelector('[data-accessibility-view-is-modal="true"]');
    expect(modalView).not.toBeNull();

    const backdrop = findButtonByLabelPrefix(host, "Close account menu");
    expect(backdrop).not.toBeNull();
    expect(backdrop?.getAttribute("role")).toBe("button");

    const itemLabels = [
      "Paired hosts",
      "Pull requests",
      "Usage",
      "Settings",
      "Pair a machine",
    ];
    for (const label of itemLabels) {
      const button = findButtonByLabelPrefix(host, label);
      expect(button).not.toBeNull();
      expect(button?.getAttribute("role")).toBe("button");
      expect(button?.getAttribute("aria-label")).toBe(label);
      expect(backdrop?.contains(button)).toBe(false);
      // Must not sit inside any outer Pressable wrapper either, or iOS AX collapses it.
      expect(button?.closest('[data-pressable-wrapper="true"]')).toBeNull();
      expect(button?.parentElement?.closest("button")).toBeNull();
    }

    act(() => {
      backdrop?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);

    unmount();
  });

  it("hides and closes the modal when the host screen loses navigation focus", () => {
    const onClose = vi.fn();
    mocks.isFocused = true;
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<AccountMenuPopover open onClose={onClose} />);
    });
    expect(host.querySelector('[data-testid="account-menu-modal"]')).not.toBeNull();

    mocks.isFocused = false;
    act(() => {
      root.render(<AccountMenuPopover open onClose={onClose} />);
    });
    expect(host.querySelector('[data-testid="account-menu-modal"]')).toBeNull();
    expect(onClose).toHaveBeenCalledTimes(1);

    act(() => {
      root.unmount();
    });
  });
});
