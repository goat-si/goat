import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

type InputProps = {
  accessibilityLabel: string;
  value: string;
  onChangeText: (value: string) => void;
};
type ActionProps = { label: string; disabled: boolean; onPress: () => void };
const state = vi.hoisted(() => ({
  refName: null as string | null,
  branch: null as string | null,
  inputs: new Map<string, InputProps>(),
  actions: new Map<string, ActionProps>(),
  worktrees: [] as Array<{ baseBranch: string; newBranch: string }>,
  focused: true,
  goBackCalls: 0,
  gitResult: Promise.resolve<object | null>(null),
  checkout: null as null | (() => void),
  checkoutDisabled: undefined as boolean | undefined,
  canManageBranchRefs: true,
  canCreateWorktree: true,
  stackOptions: [] as Array<Record<string, unknown>>,
  screenContentFit: [] as Array<boolean | undefined>,
  scrollClassNames: [] as Array<string | undefined>,
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: () => state.goBackCalls++, isFocused: () => state.focused }),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  useWindowDimensions: () => ({ height: 800 }),
  View: ({ children }: { children: ReactNode }) => children,
  ScrollView: ({ children, className }: { children: ReactNode; className?: string }) => {
    state.scrollClassNames.push(className);
    return children;
  },
  Pressable: (props: { onPress: () => void; disabled?: boolean }) => {
    state.checkout = props.onPress;
    state.checkoutDisabled = props.disabled;
    return null;
  },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ bottom: 0 }),
}));
vi.mock("../../../components/ui/AndroidScreenHeader", () => ({ AndroidSheetHeader: () => null }));
vi.mock("../../../components/ui/SheetHeader", () => ({ SheetHeader: () => null }));
vi.mock("../../../components/ui/ScreenContent", () => ({
  ScreenContent: ({ children, fitToContents }: { children: ReactNode; fitToContents?: boolean }) => {
    state.screenContentFit.push(fitToContents);
    return children;
  },
}));
vi.mock("../../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: { options: Record<string, unknown> }) => {
    state.stackOptions.push(props.options);
    return null;
  },
}));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children: ReactNode }) => children,
  AppTextInput: (props: InputProps) => {
    state.inputs.set(props.accessibilityLabel, props);
    return null;
  },
}));
vi.mock("../../../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: state.refName === null ? undefined : { refName: state.refName },
  }),
}));
vi.mock("../../../state/use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: { environmentId: "environment", branch: state.branch },
  }),
}));
vi.mock("../../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({
    selectedThreadCwd: "/repo",
    selectedThreadWorktreePath: null,
  }),
}));
vi.mock("../../../state/use-selected-thread-git-state", () => ({
  useSelectedThreadGitState: () => ({
    selectedThreadBranches: [{ name: "release/stable", worktreePath: null }],
    gitOperationLabel: null,
  }),
}));
vi.mock("../../../state/queries", () => ({
  usePaginatedBranches: () => ({
    data: null,
    refs: [{ name: "main", current: false, isDefault: true, isRemote: false, worktreePath: null }],
    isPending: false,
  }),
}));
vi.mock("../../../state/use-selected-thread-git-actions", () => ({
  useSelectedThreadGitActions: () => ({
    canChangeThreadBranch: true,
    canManageBranchRefs: state.canManageBranchRefs,
    canCreateWorktree: state.canCreateWorktree,
    onCreateSelectedThreadBranch: () => state.gitResult,
    onCheckoutSelectedThreadBranch: () => state.gitResult,
    onCreateSelectedThreadWorktree: (input: { baseBranch: string; newBranch: string }) => {
      state.worktrees.push(input);
      return state.gitResult;
    },
  }),
}));
vi.mock("../../../state/vcs", () => ({ vcsEnvironment: { branch: () => null } }));
vi.mock("./gitSheetComponents", () => ({
  GitActionFailure: () => null,
  SheetActionButton: (props: ActionProps) => {
    state.actions.set(props.label, props);
    return null;
  },
}));

import { GitBranchesSheet } from "./GitBranchesSheet";

function setup(branch: string | null = null) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  state.refName = null;
  state.branch = branch;
  state.inputs.clear();
  state.actions.clear();
  state.worktrees = [];
  state.focused = true;
  state.goBackCalls = 0;
  state.gitResult = Promise.resolve(null);
  state.checkout = null;
  state.checkoutDisabled = undefined;
  state.canManageBranchRefs = true;
  state.canCreateWorktree = true;
  state.stackOptions = [];
  state.screenContentFit = [];
  state.scrollClassNames = [];
  const root = createRoot(document.createElement("div"));
  const render = () =>
    act(() => {
      root.render(
        <GitBranchesSheet
          route={{ params: { environmentId: "environment", threadId: "thread" } }}
        />,
      );
    });
  render();
  return {
    render,
    edit(label: string, value: string) {
      act(() => state.inputs.get(label)!.onChangeText(value));
    },
    create() {
      act(() => state.actions.get("Create worktree")!.onPress());
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
    },
  };
}

it("keeps the Android sheet at its fixed stack detent and scrolls branches inside it (PHIL-04)", () => {
  using _screen = setup();
  // The route's formSheetDetents stay in charge: no per-screen fitToContents override that grows with the list.
  expect(state.stackOptions.some((options) => options.sheetAllowedDetents === "fitToContents")).toBe(false);
  expect(state.screenContentFit.length).toBeGreaterThan(0);
  expect(state.screenContentFit.every((fit) => fit !== true)).toBe(true);
  // The branch list fills the fixed sheet and scrolls, on both platforms.
  expect(state.scrollClassNames.length).toBeGreaterThan(0);
  expect(state.scrollClassNames.every((name) => name?.split(/\s+/).includes("flex-1"))).toBe(true);
  expect(state.scrollClassNames.some((name) => name?.includes("grow-0"))).toBe(false);
});

it.each([null, "stale-branch"])(
  "uses the loaded checkout branch when thread metadata is %s",
  (branch) => {
    using screen = setup(branch);
    screen.edit("Worktree branch name", "feature/new-worktree");
    state.refName = "release/stable";
    screen.render();
    screen.create();
    expect(state.worktrees).toEqual([
      { baseBranch: "release/stable", newBranch: "feature/new-worktree" },
    ]);
  },
);

it.each(["custom-base", ""])("preserves an edited base %j when status arrives", (base) => {
  using screen = setup();
  screen.edit("Worktree base branch", base);
  screen.edit("Worktree branch name", "feature/new-worktree");
  state.refName = "release/stable";
  screen.render();
  expect(state.inputs.get("Worktree base branch")!.value).toBe(base);
  expect(state.actions.get("Create worktree")!.disabled).toBe(base === "");
  screen.create();
  expect(state.worktrees).toEqual(
    base === "" ? [] : [{ baseBranch: base, newBranch: "feature/new-worktree" }],
  );
});

it.each(["Create worktree", "Create & checkout", "checkout"])(
  "does not navigate back after %s finishes out of focus",
  async (action) => {
    using screen = setup();
    const result = Promise.withResolvers<object>();
    state.gitResult = result.promise;
    screen.edit("New branch name", "feature/new-branch");
    screen.edit("Worktree branch name", "feature/new-worktree");
    act(() => {
      if (action === "checkout") state.checkout?.();
      else state.actions.get(action)?.onPress();
    });
    state.focused = false;
    await act(async () => {
      result.resolve({ refName: "feature/ready" });
      await result.promise;
    });
    expect(state.goBackCalls).toBe(0);
  },
);

it("disables branch creation, branch switching, and worktree creation when canManageBranchRefs is false", () => {
  using screen = setup();
  screen.edit("New branch name", "feature/new-branch");
  screen.edit("Worktree branch name", "feature/new-worktree");
  state.refName = "main";
  state.canManageBranchRefs = false;
  state.canCreateWorktree = false;
  screen.render();

  expect(state.actions.get("Create & checkout")!.disabled).toBe(true);
  expect(state.actions.get("Create worktree")!.disabled).toBe(true);
  expect(state.checkoutDisabled).toBe(true);
});


it("enables phone branch actions while worktree creation remains disabled", () => {
  using screen = setup();
  screen.edit("New branch name", "feature/new");
  screen.edit("Worktree branch name", "feature/worktree");
  state.refName = "main";
  state.canManageBranchRefs = true;
  state.canCreateWorktree = false;
  screen.render();
  expect(state.actions.get("Create & checkout")!.disabled).toBe(false);
  expect(state.checkoutDisabled).toBe(false);
  expect(state.actions.get("Create worktree")!.disabled).toBe(true);
});
