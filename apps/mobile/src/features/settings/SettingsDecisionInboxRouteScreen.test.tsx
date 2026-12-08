import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  query: vi.fn(),
  navigate: vi.fn(),
  selectedTargets: [{ environmentId: "origin", label: "Origin" }] as Array<{
    environmentId: string;
    label: string;
  }>,
  savedConnectionsById: { origin: {} } as Record<string, unknown>,
}));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? Object.entries(vars).reduce(
          (text, [key, value]) => text.replaceAll(`{${key}}`, String(value)),
          source,
        )
      : source,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({
    children,
    accessibilityRole,
  }: {
    children?: ReactNode;
    accessibilityRole?: string;
  }) => <span role={accessibilityRole}>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({
    label,
    onPress,
    disabled,
  }: {
    label: string;
    onPress: () => void;
    disabled?: boolean;
  }) => (
    <button type="button" disabled={disabled} onClick={onPress}>
      {label}
    </button>
  ),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: ({ children }: { children?: ReactNode }) => <main>{children}</main>,
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children?: ReactNode }) => <section>{children}</section>,
}));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  AndroidSettingsEnvironmentFilter: () => null,
  SettingsEnvironmentFilterHeader: () => null,
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    // A fresh list per render, as the real filter hook returns.
    selectedTargets: [...state.selectedTargets],
  }),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({ savedConnectionsById: state.savedConnectionsById }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: state.navigate }),
}));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => state.query() }));
vi.mock("../../state/server", () => ({
  serverEnvironment: { decisionItems: (target: unknown) => target },
}));

import { SettingsDecisionInboxRouteScreen } from "./SettingsDecisionInboxRouteScreen";

it.each([
  {
    title: "baseline-failing: reports unavailable destinations and truncated results",
    partial: true,
  },
  {
    title: "preservation: refreshes remote decisions while keeping mobile Settings read-only",
    partial: false,
  },
])("$title", async ({ partial }) => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const item = {
    id: "same-id",
    source: "decision",
    title: "Remote rollout",
    context: "Choose one host",
    from: { host: "worker", environmentId: "destination" },
    status: "open",
    requiredProfile: "maintainer",
    humanRequired: false,
    options: [{ id: "stage", label: "Stage rollout", consequence: "Canary first" }],
    recommended: null,
    answer: null,
    expiresAt: null,
  };
  const refresh = vi.fn(() => {
    state.query.mockReturnValue({
      data: {
        items: [{ ...item, title: "Refreshed remote rollout" }],
        unavailableHosts: [],
        truncated: false,
      },
      refresh,
      isPending: false,
      error: null,
    });
  });
  state.query.mockReset().mockReturnValue({
    data: {
      items: [item],
      unavailableHosts: partial
        ? [{ host: "offline", code: "unavailable", message: "Update GOAT on offline." }]
        : [],
      truncated: partial,
    },
    refresh,
    isPending: false,
    error: null,
  });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  using _cleanup = {
    [Symbol.dispose]() {
      act(() => root.unmount());
      container.remove();
    },
  };
  await act(async () => root.render(<SettingsDecisionInboxRouteScreen />));
  expect(container.textContent).toContain("worker");
  if (partial) {
    expect(container.textContent).toContain("Update GOAT on offline.");
    expect(container.textContent).toContain("Some decisions are not shown.");
  }
  expect(container.querySelector("input, textarea")).toBeNull();
  expect([...container.querySelectorAll("button")].map((button) => button.textContent)).toEqual([
    "Show answered and expired",
    "Refresh",
  ]);
  await act(async () =>
    [...container.querySelectorAll("button")]
      .find((button) => button.textContent === "Refresh")
      ?.click(),
  );
  await act(async () => root.render(<SettingsDecisionInboxRouteScreen />));
  expect(container.textContent).toContain("Refreshed remote rollout");
  expect(container.textContent).not.toContain("Update GOAT on offline.");
});

async function renderInbox() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.query.mockReturnValue({
    data: { items: [], unavailableHosts: [], truncated: false },
    error: null,
    isPending: false,
    refresh: vi.fn(),
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<SettingsDecisionInboxRouteScreen />));
  const buttons = () => [...container.querySelectorAll("button")].map((b) => b.textContent);
  return { container, buttons, unmount: () => act(async () => root.unmount()) };
}

it("points to the Inbox tab for answering, since the phone answers decisions there", async () => {
  const screen = await renderInbox();
  expect(screen.container.textContent).toContain("Answer open decisions in the Inbox tab.");
  expect(screen.container.textContent).not.toContain("web or desktop");
  await screen.unmount();
});

it("before the first pairing, says why the list is empty and offers Pair a machine", async () => {
  state.selectedTargets = [];
  state.savedConnectionsById = {};
  try {
    const screen = await renderInbox();
    expect(screen.container.textContent).toContain(
      "Pair a machine to see the decisions its agents ask for.",
    );
    expect(screen.container.textContent).not.toMatch(/environment/i);
    expect(screen.buttons()).toEqual(["Pair a machine"]);
    await act(async () => screen.container.querySelector("button")?.click());
    expect(state.navigate).toHaveBeenCalledWith("SettingsEnvironmentNew", { intent: "hub" });
    await screen.unmount();
  } finally {
    state.selectedTargets = [{ environmentId: "origin", label: "Origin" }];
    state.savedConnectionsById = { origin: {} };
  }
});

it("with machines paired but none connected or chosen, says when decisions show", async () => {
  state.selectedTargets = [];
  try {
    const screen = await renderInbox();
    expect(screen.container.textContent).toContain(
      "Decisions show here when a paired machine is connected.",
    );
    expect(screen.container.textContent).not.toMatch(/environment/i);
    expect(screen.buttons()).toEqual([]);
    await screen.unmount();
  } finally {
    state.selectedTargets = [{ environmentId: "origin", label: "Origin" }];
  }
});
