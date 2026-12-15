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
  /** What the host answers to the Computer Use status check, per environment. */
  computerUse: {} as Record<string, { data: unknown; error: string | null }>,
  /** Every environment the checklist asked the Computer Use status of, in render order (null = none). */
  computerUseQueries: [] as Array<string | null>,
  /** Layout callbacks of the elements that carry a testID, to play the native layout pass. */
  layout: {} as Record<
    string,
    {
      onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
      onTextLayout?: (event: { nativeEvent: { lines: Array<{ width: number }> } }) => void;
    }
  >,
}));

type LayoutProps = {
  testID?: string;
  className?: string;
  onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
  onTextLayout?: (event: { nativeEvent: { lines: Array<{ width: number }> } }) => void;
};
function captureLayout(props: LayoutProps) {
  if (props.testID) mocks.layout[props.testID] = { onLayout: props.onLayout, onTextLayout: props.onTextLayout };
}

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  AccessibilityInfo: { announceForAccessibility: mocks.announce },
  View: (props: LayoutProps & { children?: ReactNode }) => {
    captureLayout(props);
    return (
      <div data-testid={props.testID} data-class={props.className}>
        {props.children}
      </div>
    );
  },
  Pressable: (
    props: LayoutProps & {
      children?: ReactNode;
      onPress?: () => void;
      accessibilityLabel?: string;
      accessibilityState?: { expanded?: boolean };
    },
  ) => {
    captureLayout(props);
    return (
      <button
        type="button"
        data-testid={props.testID}
        data-class={props.className}
        aria-label={props.accessibilityLabel}
        aria-expanded={props.accessibilityState?.expanded}
        onClick={props.onPress}
      >
        {props.children}
      </button>
    );
  },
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

vi.mock("../../../state/server", () => ({
  serverEnvironment: {
    computerUse: (key: { environmentId: string }) => ({ computerUseOf: key.environmentId }),
  },
}));

vi.mock("../../../state/query", () => ({
  useEnvironmentQuery: (atom: { computerUseOf: string } | null) => {
    mocks.computerUseQueries.push(atom?.computerUseOf ?? null);
    return atom === null
      ? { data: null, error: null }
      : (mocks.computerUse[atom.computerUseOf] ?? { data: null, error: null });
  },
}));

vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../../components/ui/AppText", () => ({
  AppText: (props: LayoutProps & { children?: ReactNode }) => {
    captureLayout(props);
    return <span data-testid={props.testID}>{props.children}</span>;
  },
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
  mocks.computerUse = {};
  mocks.computerUseQueries = [];
  mocks.layout = {};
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

  it("maps an unlisted machine to localized recovery copy instead of raw runtime detail", () => {
    act(() => {
      root.render(
        <OnboardingDiagnosticsBanner
          error="Studio no longer lists this phone (it was removed or replaced there). Pair this phone with Studio again."
          stage="connection"
          context={{ machine: "Studio" }}
        />,
      );
    });

    expect(container.textContent).toContain("Removed from machine");
    expect(container.textContent).toContain(
      "Studio no longer lists this phone. Pair it again from Settings › Machines › Devices that can connect › Pair a device on Studio.",
    );
    expect(container.textContent).not.toContain("(it was removed or replaced there)");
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

const PEN_VISIBILITY = {
  isGoat2HostMode: true,
  isPenMode: true,
  showAccountRow: false,
  showNotificationsRow: true,
  showHubDevicesRow: false,
  showGoatConnectComingSoonRow: false,
  showServerSettingsSection: false,
  showScheduledTasksRow: false,
};

function renderChecklist() {
  act(() => {
    root.render(<MobileSetupChecklistSection visibility={PEN_VISIBILITY} />);
  });
}

function connected(environmentId: string, environmentLabel = "Studio Mac") {
  return { environmentId, environmentLabel, connectionState: "connected", connectionError: null };
}

// #5643: the checklist passed computer_use as never applicable, so "Set up Computer Use" could never show.
describe("MobileSetupChecklistSection: Set up Computer Use", () => {
  it("shows the step for a paired computer that can run Computer Use and opens that computer's page", () => {
    mocks.environments = [connected("env-1")];
    mocks.computerUse = {
      "env-1": { data: { platform: "darwin", running: false, tools: "unavailable" }, error: null },
    };
    renderChecklist();

    expect(container.textContent).toContain("2 of 4 complete");
    const row = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Set up Computer Use, Not set up"]',
    );
    expect(row).not.toBeNull();
    act(() => row?.click());
    expect(mocks.navigate).toHaveBeenCalledWith("SettingsEnvironmentDetail", { environmentId: "env-1" });
  });

  it("marks the step done once agents can use Computer Use there", () => {
    mocks.environments = [connected("env-1")];
    mocks.computerUse = {
      "env-1": { data: { platform: "darwin", running: true, tools: "available" }, error: null },
    };
    renderChecklist();
    expect(container.textContent).toContain("3 of 4 complete");
    expect(
      container.querySelector('button[aria-label="Set up Computer Use, Done"]'),
    ).not.toBeNull();
  });

  it("leaves the step out for a host that cannot run it or whose first check failed", () => {
    mocks.environments = [connected("env-1")];
    mocks.computerUse = { "env-1": { data: { platform: "other", running: false }, error: null } };
    renderChecklist();
    expect(container.textContent).not.toContain("Set up Computer Use");
    expect(container.textContent).toContain("2 of 3 complete");

    mocks.computerUse = { "env-1": { data: null, error: "computer_use_permissions is not available" } };
    renderChecklist();
    expect(container.textContent).not.toContain("Set up Computer Use");
  });

  it("keeps the last status through a failed refresh", () => {
    mocks.environments = [connected("env-1")];
    mocks.computerUse = {
      "env-1": { data: { platform: "linux", running: false, tools: "unavailable" }, error: null },
    };
    renderChecklist();
    expect(container.textContent).toContain("Set up Computer Use");
    // A refresh that fails may carry no value at all; the row the person already saw stays.
    mocks.computerUse = { "env-1": { data: null, error: "Socket error" } };
    renderChecklist();
    expect(container.textContent).toContain("Set up Computer Use");
    expect(container.textContent).toContain("2 of 4 complete");
    // Another computer's last answer is not carried over.
    mocks.environments = [connected("env-2", "Laptop")];
    mocks.computerUse = { "env-2": { data: null, error: "Socket error" } };
    renderChecklist();
    expect(container.textContent).not.toContain("Set up Computer Use");
  });

  it("asks the first connected computer, and follows it when that changes", () => {
    mocks.environments = [
      { environmentId: "env-1", environmentLabel: "Laptop", connectionState: "error", connectionError: "asleep" },
      connected("env-2", "Studio Mac"),
    ];
    renderChecklist();
    expect(mocks.computerUseQueries.at(-1)).toBe("env-2");

    mocks.environments = [connected("env-1", "Laptop"), connected("env-2", "Studio Mac")];
    renderChecklist();
    expect(mocks.computerUseQueries.at(-1)).toBe("env-1");
  });

  it("does not ask the host while the checklist is dismissed, and asks again when it is reopened", () => {
    mocks.environments = [connected("env-1")];
    mocks.prefs = { onboardingChecklistDismissed: true };
    renderChecklist();
    expect(mocks.computerUseQueries.every((environmentId) => environmentId === null)).toBe(true);

    const show = container.querySelector<HTMLButtonElement>('button[aria-label="Show checklist"]');
    act(() => show?.click());
    expect(mocks.computerUseQueries.at(-1)).toBe("env-1");
  });
});

// #5609: at Android 200% text and a large display size the Korean header kept the title beside "체크리스트 숨기기" and
// wrapped it about one glyph a line.
describe("MobileSetupChecklistSection: header at large text sizes", () => {
  function layout(testID: string, width: number) {
    act(() => mocks.layout[testID]?.onLayout?.({ nativeEvent: { layout: { width, height: 44 } } }));
  }
  function titleLines(widths: ReadonlyArray<number>) {
    act(() =>
      mocks.layout["setup-checklist-title"]?.onTextLayout?.({
        nativeEvent: { lines: widths.map((width) => ({ width })) },
      }),
    );
  }
  const header = () => container.querySelector('[data-testid="setup-checklist-header"]');
  const toggle = () => container.querySelector('[data-testid="setup-checklist-toggle"]');

  it("puts the action on its own row when the title cannot fit beside it, keeping label, state and order", () => {
    mocks.environments = [connected("env-1")];
    renderChecklist();
    expect(header()?.getAttribute("data-class")).toContain("flex-row");

    // Korean at 200%: the title wraps glyph by glyph in the narrow column beside the action.
    layout("setup-checklist-header", 268);
    layout("setup-checklist-toggle", 240);
    titleLines([26, 26, 26, 26, 26, 26, 26, 26]);
    expect(header()?.getAttribute("data-class")).not.toContain("flex-row");
    expect(toggle()?.getAttribute("data-class")).toContain("self-start");
    expect(toggle()?.getAttribute("aria-label")).toBe("Hide checklist");
    expect(toggle()?.getAttribute("aria-expanded")).toBe("true");
    expect(toggle()?.getAttribute("data-class")).toContain("min-h-11");
    // Reading order stays title, progress, action.
    const title = container.querySelector('[data-testid="setup-checklist-title"]')!;
    expect(title.compareDocumentPosition(toggle()!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // With the full width the title is one line; the header stays stacked instead of flipping back.
    titleLines([208]);
    expect(header()?.getAttribute("data-class")).not.toContain("flex-row");
  });

  it("keeps one row at default sizes", () => {
    mocks.environments = [connected("env-1")];
    renderChecklist();
    layout("setup-checklist-header", 358);
    layout("setup-checklist-toggle", 104);
    titleLines([101]);
    expect(header()?.getAttribute("data-class")).toContain("flex-row");
    expect(toggle()?.getAttribute("data-class")).not.toContain("self-start");
  });

  it("also makes room for a progress line longer than the title", () => {
    mocks.environments = [connected("env-1")];
    renderChecklist();
    layout("setup-checklist-header", 300);
    layout("setup-checklist-toggle", 150);
    titleLines([100]);
    expect(header()?.getAttribute("data-class")).toContain("flex-row");
    act(() =>
      mocks.layout["setup-checklist-progress"]?.onTextLayout?.({
        nativeEvent: { lines: [{ width: 120 }, { width: 90 }] },
      }),
    );
    expect(header()?.getAttribute("data-class")).not.toContain("flex-row");
  });
});
