// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  openTerminalInThread: vi.fn(),
}));

vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { readonly testID?: string; readonly children?: ReactNode }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
  Pressable: (props: {
    readonly testID?: string;
    readonly onPress?: () => void;
    readonly children?: ReactNode;
  }) => (
    <button type="button" data-testid={props.testID} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: {
    readonly label: string;
    readonly onPress?: () => void;
  }) => (
    <button type="button" data-button={props.label} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { readonly title: string; readonly action?: ReactNode }) => (
    <div>
      <span>{props.title}</span>
      {props.action}
    </div>
  ),
}));
vi.mock("../../state/entities", () => ({
  useThreadShells: () => [
    { environmentId: EnvironmentId.make("env-1"), id: ThreadId.make("t-1"), title: "API Server" },
    { environmentId: EnvironmentId.make("env-1"), id: ThreadId.make("t-2"), title: "Build Watch" },
  ],
}));
vi.mock("../../state/workspace", () => ({ useWorkspaceEnvironments: () => [] }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: {
      "--color-foreground": "#0d0d0d",
      "--color-foreground-muted": "#5d5d5d",
      "--color-border": "#ececec",
      "--color-card": "#ffffff",
      "--color-grouped-card": "#f3f3f3",
      "--color-primary": "#0d0d0d",
      "--color-primary-foreground": "#ffffff",
      "--color-focus": "#0169cc",
    },
  }),
}));
vi.mock("../terminal/openThreadTerminal", () => ({
  openTerminalInThread: mocks.openTerminalInThread,
}));
vi.mock("../terminal/useTerminalSummariesAcross", () => ({ useTerminalSummariesAcross: () => [] }));

import { ThreadsTerminalsView } from "./ThreadsTerminalsView";

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  mocks.openTerminalInThread.mockReset();
  for (const root of roots.splice(0)) await act(() => root.unmount());
});

it("renders connected machines header, new terminal action, and status filter chips", async () => {
  const onNewTerminal = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);

  const envId = EnvironmentId.make("env-1");
  const scope = {
    environments: [
      {
        environmentId: envId,
        environmentLabel: "MacBook Pro",
        isEnabled: true,
        connectionState: "connected" as const,
      },
    ],
    terminals: [
      {
        environmentId: envId,
        summary: {
          threadId: ThreadId.make("t-1"),
          terminalId: "term-1",
          cwd: "/Users/dev/goat",
          worktreePath: null,
          status: "running" as const,
          pid: 10,
          exitCode: null,
          exitSignal: null,
          hasRunningSubprocess: true,
          label: "Terminal 1",
          updatedAt: "2026-12-14T00:00:00.000Z",
          programState: {
            state: "blocked" as const,
            blockedKind: "permission" as const,
            title: "Approve deploy",
          },
        },
      },
      {
        environmentId: envId,
        summary: {
          threadId: ThreadId.make("t-2"),
          terminalId: "term-2",
          cwd: "/Users/dev/api",
          worktreePath: null,
          status: "exited" as const,
          pid: null,
          exitCode: 0,
          exitSignal: null,
          hasRunningSubprocess: false,
          label: "Terminal 2",
          updatedAt: "2026-12-14T00:00:00.000Z",
        },
      },
    ],
    toggle: { selected: true, count: 2, onToggle: () => {} },
  };

  await act(() =>
    root.render(
      <ThreadsTerminalsView scope={scope as never} onNewTerminal={onNewTerminal} />,
    ),
  );

  expect(container.textContent).toContain("MacBook Pro connected");
  expect(container.querySelector('[data-testid="threads-terminal-term-1"]')).not.toBeNull();
  expect(container.querySelector('[data-testid="threads-terminal-term-2"]')).not.toBeNull();

  // Filter to Needs you: only term-1 remains.
  const needsChip = container.querySelector('[data-testid="threads-terminals-filter-needs_you"]') as HTMLButtonElement;
  await act(() => needsChip.click());
  expect(container.querySelector('[data-testid="threads-terminal-term-1"]')).not.toBeNull();
  expect(container.querySelector('[data-testid="threads-terminal-term-2"]')).toBeNull();

  // Filter to Running: shows filtered empty state with reset.
  const runningChip = container.querySelector('[data-testid="threads-terminals-filter-running"]') as HTMLButtonElement;
  await act(() => runningChip.click());
  expect(container.querySelector('[data-testid="threads-terminals-filter-empty"]')).not.toBeNull();

  // Clicking New terminal calls onNewTerminal.
  const newBtn = container.querySelector('[data-button="New terminal"]') as HTMLButtonElement;
  await act(() => newBtn.click());
  expect(onNewTerminal).toHaveBeenCalledOnce();
});
