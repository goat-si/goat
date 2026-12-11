// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mockState = vi.hoisted(() => {
  (globalThis as Record<string, unknown>).__DEV__ = false;
  return {
    shell: null as EnvironmentThreadShell | null,
  };
});

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Pressable: (props: { readonly children?: ReactNode; readonly onPress?: () => void }) =>
    createElement("button", { type: "button", onClick: props.onPress }, props.children),
  ScrollView: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
  View: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));

vi.mock("react-native-screens", () => ({
  ScreenStack: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  StackActions: { replace: vi.fn() },
  useNavigation: () => ({ dispatch: vi.fn(), goBack: vi.fn() }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => mockState.shell,
}));

vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: { stopHeldTurn: { permissionAtom: vi.fn() } },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidSheetHeader: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
  nativeHeaderScrollEdgeEffects: () => ({}),
}));
vi.mock("../../native/ThemedScreenStack", () => ({
  NativeHeader: () => null,
  NativeScreen: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: { runStopAtom: vi.fn(), startHoldAtom: vi.fn(), threadAtom: vi.fn() },
  environmentThreadShells: { threadShellAtom: vi.fn(() => "threadShellAtom") },
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ usesSplitView: false }),
}));

import { ThreadBackgroundWorkSheet } from "./ThreadBackgroundWorkSheet";

function makeThreadWithStatus(
  status: "waiting" | "starting" | "preparing",
): EnvironmentThreadShell {
  return {
    id: ThreadId.make("t-1"),
    environmentId: EnvironmentId.make("env-1"),
    pendingBackgroundTasks: [],
    pullRequests: [
      {
        host: "github",
        repository: "org/repo",
        number: 42,
        url: "https://github.com/org/repo/pull/42",
        watch: { checksPending: true },
      },
    ],
    runtime: { status, activeRunId: "run-1" },
  } as unknown as EnvironmentThreadShell;
}

describe("ThreadBackgroundWorkSheet runtime active check", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it.each(["waiting", "starting", "preparing"] as const)(
    "treats %s runtime as active so PR watches are omitted while parent run is active",
    async (runtimeStatus) => {
      mockState.shell = makeThreadWithStatus(runtimeStatus);
      const container = document.createElement("div");
      const root = createRoot(container);
      await act(async () =>
        root.render(
          createElement(ThreadBackgroundWorkSheet, {
            route: {
              params: {
                environmentId: EnvironmentId.make("env-1"),
                threadId: ThreadId.make("t-1"),
              },
            },
          }),
        ),
      );
      expect(container.textContent).toContain("Nothing running in the background.");
      await act(async () => root.unmount());
    },
  );
});
