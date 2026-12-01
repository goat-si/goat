import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  root: "",
  cwd: "",
  operationLabel: null as string | null,
  discoveryCalls: 0,
  branchCalls: 0,
}));

vi.mock("./use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: { environmentId: "environment-1" },
    selectedThreadProject: { workspaceRoot: harness.root },
  }),
}));
vi.mock("./use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: harness.cwd }),
}));
vi.mock("./use-vcs-action-state", () => ({
  useVcsActionState: () => ({ currentLabel: harness.operationLabel }),
}));
vi.mock("./sourceControl", () => ({
  sourceControlEnvironment: {
    discovery: (input: unknown) => {
      harness.discoveryCalls += 1;
      return input;
    },
  },
}));
vi.mock("./query", () => ({ useEnvironmentQuery: () => ({ data: null }) }));
vi.mock("./queries", () => ({
  useBranches: ({ environmentId, cwd }: { environmentId: string | null; cwd: string | null }) => {
    if (environmentId === null || cwd === null) {
      return { data: null, isPending: false };
    }
    harness.branchCalls += 1;
    return {
      data: {
        refs: NodeChildProcess.execFileSync(
          "git",
          ["for-each-ref", "--format=%(refname:short) %(HEAD)", "refs/heads"],
          {
            cwd,
            encoding: "utf8",
          },
        )
          .trim()
          .split("\n")
          .map((line) => ({
            name: line.split(" ")[0],
            current: line.endsWith("*"),
            isRemote: false,
          })),
      },
      isPending: false,
    };
  },
}));

import { useSelectedThreadGitState } from "./use-selected-thread-git-state";

it("marks the selected checkout's branch current when switching threads in one project", () => {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "mobile-branches-"));
  const git = (...args: string[]) =>
    NodeChildProcess.execFileSync("git", ["-c", "commit.gpgsign=false", ...args], {
      cwd: directory,
      encoding: "utf8",
      stdio: "pipe",
    });
  const root = createRoot(document.createElement("div"));
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  let currentBranches: string[] = [];
  function Consumer() {
    const { selectedThreadBranches } = useSelectedThreadGitState();
    useLayoutEffect(() => {
      currentBranches = selectedThreadBranches
        .filter((branch) => branch.current)
        .map((branch) => branch.name);
    }, [selectedThreadBranches]);
    return null;
  }

  try {
    git("init", "--initial-branch=main");
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "commit",
      "--allow-empty",
      "-m",
      "initial",
    );
    const worktree = NodePath.join(directory, "linked");
    git("worktree", "add", "-b", "feature/mobile", worktree);
    harness.root = directory;
    harness.cwd = directory;
    act(() => root.render(<Consumer />));
    expect(currentBranches).toEqual(["main"]);

    harness.cwd = worktree;
    act(() => root.render(<Consumer />));
    expect(currentBranches).toEqual(["feature/mobile"]);

    harness.cwd = directory;
    act(() => root.render(<Consumer />));
    expect(currentBranches).toEqual(["main"]);
  } finally {
    act(() => root.unmount());
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
});

it("defers sourceControl.discover and vcs.listRefs when disabled while keeping local gitOperationLabel", () => {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "mobile-branches-defer-"));
  const git = (...args: string[]) =>
    NodeChildProcess.execFileSync("git", ["-c", "commit.gpgsign=false", ...args], {
      cwd: directory,
      encoding: "utf8",
      stdio: "pipe",
    });
  const root = createRoot(document.createElement("div"));
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  let observed: { label: string | null; branchCount: number } = { label: null, branchCount: 0 };

  function Consumer({ enabled }: { readonly enabled: boolean }) {
    const state = useSelectedThreadGitState({ enabled });
    useLayoutEffect(() => {
      observed = {
        label: state.gitOperationLabel,
        branchCount: state.selectedThreadBranches.length,
      };
    }, [state.gitOperationLabel, state.selectedThreadBranches]);
    return null;
  }

  try {
    git("init", "--initial-branch=main");
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "commit",
      "--allow-empty",
      "-m",
      "initial",
    );
    harness.root = directory;
    harness.cwd = directory;
    harness.operationLabel = "Pulling…";
    harness.discoveryCalls = 0;
    harness.branchCalls = 0;

    act(() => root.render(<Consumer enabled={false} />));
    expect(harness.discoveryCalls).toBe(0);
    expect(harness.branchCalls).toBe(0);
    expect(observed).toEqual({ label: "Pulling…", branchCount: 0 });

    act(() => root.render(<Consumer enabled={true} />));
    expect(harness.discoveryCalls).toBe(1);
    expect(harness.branchCalls).toBe(1);
    expect(observed).toEqual({ label: "Pulling…", branchCount: 1 });
  } finally {
    harness.operationLabel = null;
    act(() => root.unmount());
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
});
