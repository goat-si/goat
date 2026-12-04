import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../components/ui/Toolbar", () => ({ Toolbar: {} }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../native/useOpenPullRequest", () => ({ useOpenPullRequest: () => vi.fn() }));
vi.mock("../../components/ui/nativeHeaderMenu.ios", () => ({ createNativeHeaderMenu: vi.fn() }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../pull-requests/pullRequestGlyphs", () => ({ PullRequestGlyph: { merged: "merged" } }));
import { gatePullQuickAction, useThreadGitMenuDefinition } from "./ThreadGitControls";

it("disables pull without host capability and permits it when advertised", () => {
  const pull = { label: "Pull", disabled: false, kind: "run_pull" } as const;
  expect(gatePullQuickAction(pull, false)).toEqual({
    ...pull,
    disabled: true,
    hint: "Branch is behind upstream. Pull or rebase in a terminal first.",
  });
  expect(gatePullQuickAction(pull, true)).toEqual(pull);
});

it("shows the disabled reason in the draft Git menu and does not run the action", async () => {
  const run = vi.fn();
  let menu: ReturnType<typeof useThreadGitMenuDefinition>;
  function Probe() {
    menu = useThreadGitMenuDefinition({
      environmentId: "env", threadId: "draft", currentBranch: "feature", hasThread: false,
      gitStatus: { isRepo: true, refName: "feature", hasWorkingTreeChanges: true, hasPrimaryRemote: true, hasUpstream: true, aheadCount: 0, behindCount: 0, workingTree: { files: [] } } as any,
      gitOperationLabel: null,
      gitWriteDisabledReason: "Start the worktree thread before changing Git",
      onPull: vi.fn(), onRunAction: run,
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(() => root.render(<Probe />));
  const quick = menu!.items.find((item) => item.id === "git-quick-action")!;
  if ("items" in quick) throw new Error("Expected an action");
  expect(quick.disabled).toBe(true);
  expect(quick.subtitle).toBe("Start the worktree thread before changing Git");
  await act(() => quick.onPress?.());
  expect(run).not.toHaveBeenCalled();
  await act(() => root.unmount());
});
