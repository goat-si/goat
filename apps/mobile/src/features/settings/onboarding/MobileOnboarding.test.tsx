// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { serializeOnboardingCheckpoint } from "@goat2/client";

import { OnboardingDiagnosticsBanner } from "../../../components/ui/OnboardingDiagnosticsBanner";
import { MobileSetupChecklistSection } from "./MobileSetupChecklistSection";

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  reconnect: vi.fn(),
  copyText: vi.fn(async (_text: string) => true),
  announce: vi.fn(),
  updatePrefs: vi.fn(),
  notificationStatus: "disabled" as "enabled" | "disabled" | "checking" | "unsupported",
  prefs: {} as Record<string, unknown>,
  environments: [] as Array<{
    environmentId: string;
    environmentLabel: string;
    connectionState: string;
    connectionError: string | null;
  }>,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  AccessibilityInfo: { announceForAccessibility: mocks.announce },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean };
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));

vi.mock("expo-constants", () => ({
  default: { expoConfig: { version: "2.0.0-test" } },
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", value: mocks.prefs }),
  useAtomSet: () => mocks.updatePrefs,
}));

vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    source.replace(/\{(\w+)\}/g, (_, k: string) => String(vars?.[k] ?? "")),
}));

vi.mock("../../../lib/copyTextWithHaptic", () => ({
  tryCopyTextWithHaptic: mocks.copyText,
}));

vi.mock("../../../lib/useNotificationPermissionStatus", () => ({
  useNotificationPermissionStatus: () => [mocks.notificationStatus, vi.fn()],
}));

vi.mock("../../../state/preferences", () => ({
  mobilePreferencesAtom: Symbol("mobilePreferencesAtom"),
  updateMobilePreferencesAtom: Symbol("updateMobilePreferencesAtom"),
}));

vi.mock("../../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({
    connectedEnvironments: mocks.environments,
    onReconnectEnvironment: mocks.reconnect,
  }),
}));

vi.mock("../../../state/workspace", () => ({
  useConnectionsReady: () => true,
}));

vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  mocks.navigate.mockReset();
  mocks.reconnect.mockReset();
  mocks.copyText.mockClear();
  mocks.announce.mockReset();
  mocks.updatePrefs.mockReset();
  mocks.notificationStatus = "disabled";
  mocks.prefs = {};
  mocks.environments = [];
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("OnboardingDiagnosticsBanner (mobile)", () => {
  it("maps iOS local network errors, expands redacted technical details, and copies redacted diagnostics", async () => {
    act(() => {
      root.render(
        <OnboardingDiagnosticsBanner
          error="os error 65 No route to host 192.168.1.20 goat2://pair?pen=secret123"
          stage="pairing"
          onRetry={mocks.reconnect}
        />,
      );
    });

    expect(container.textContent).toContain("Local Network permission is off");

    const toggle = container.querySelector<HTMLButtonElement>('button[aria-label="Technical details"]');
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle?.click());
    expect(container.textContent).not.toContain("secret123");
    expect(container.textContent).toContain("[REDACTED]");

    const copyBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Copy diagnostics"]');
    await act(async () => {
      copyBtn?.click();
      await Promise.resolve();
    });
    expect(mocks.copyText).toHaveBeenCalledTimes(1);
    const payload = String(mocks.copyText.mock.calls[0]?.[0] ?? "");
    expect(payload).toContain("Category: local_network_denied");
    expect(payload).not.toContain("secret123");
  });
});

describe("MobileSetupChecklistSection", () => {
  it("tracks pair -> live connection -> notifications in Pen mode, surfaces inline connection diagnostics, and supports hide/show re-entry", () => {
    const fixedNow = 1_765_320_000_000;
    vi.spyOn(Date, "now").mockReturnValue(fixedNow);
    mocks.prefs = {
      onboardingCheckpointJson: serializeOnboardingCheckpoint({
        version: 1,
        surface: "mobile",
        stage: "pair",
        updatedAtMs: fixedNow - 2_000,
        restoreAttempts: 1,
        lastSessionId: "m1",
        draft: {},
      }),
    };
    mocks.environments = [
      {
        environmentId: "env-1",
        environmentLabel: "Studio Mac",
        connectionState: "error",
        connectionError: "ETIMEDOUT: host asleep",
      },
    ];

    act(() => {
      root.render(
        <MobileSetupChecklistSection
          visibility={{
            isGoat2HostMode: true,
            isPenMode: true,
            showAccountRow: false,
            showNotificationsRow: true,
            showHubDevicesRow: false,
            showGoatConnectComingSoonRow: false,
            showServerSettingsSection: false,
            showScheduledTasksRow: false,
          }}
        />,
      );
    });

    // Pen mode hides Account & Providers, showing 3 applicable steps (1 of 3 done: paired, offline).
    expect(container.textContent).toContain("1 of 3 complete");
    expect(container.textContent).toContain("Pair a computer");
    expect(container.textContent).toContain("Verify live connection");
    expect(container.textContent).toContain("Enable notifications");
    expect(container.textContent).not.toContain("Connect an AI provider");
    // Inline humanized diagnostics shown for the errored paired machine.
    expect(container.textContent).toContain("Computer is unreachable or asleep");

    // Reset progress clears checkpoint with explicit null so stored preferences cannot resurrect it.
    const resetBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Reset progress"]');
    act(() => resetBtn?.click());
    expect(mocks.updatePrefs).toHaveBeenCalledWith({ onboardingCheckpointJson: null });

    // Hide checklist persists dismissal preference.
    const hideBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Hide checklist"]');
    act(() => hideBtn?.click());
    expect(mocks.updatePrefs).toHaveBeenCalledWith({ onboardingChecklistDismissed: true });
  });
});
