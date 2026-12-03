import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  selectedThread: null as null | Record<string, unknown>,
  detailWorktreePath: null as string | null,
}));

vi.mock("./use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: harness.selectedThread,
    selectedThreadProject: { workspaceRoot: "/Users/me/Developer/goat2_review" },
  }),
}));
vi.mock("./use-thread-detail", () => ({
  useSelectedThreadWorktreePath: () => harness.detailWorktreePath,
}));

import { useSelectedThreadWorktree } from "./use-selected-thread-worktree";

function readWorktree(thread: Record<string, unknown>, detailWorktreePath: string | null = null) {
  harness.selectedThread = thread;
  harness.detailWorktreePath = detailWorktreePath;
  let result: ReturnType<typeof useSelectedThreadWorktree> | null = null;
  function Probe() {
    result = useSelectedThreadWorktree();
    return null;
  }
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  act(() => root.render(<Probe />));
  act(() => root.unmount());
  return result!;
}

it("gives a remote machine's thread no cwd, so panels never read the paired host's same-named folder", () => {
  const worktreePath = "/Users/me/Developer/goat2_review";
  expect(
    readWorktree({ environmentId: "paired", id: "local-thread", worktreePath, source: {} }),
  ).toEqual({ selectedThreadWorktreePath: worktreePath, selectedThreadCwd: worktreePath });
  expect(
    readWorktree({
      environmentId: "paired",
      id: "goat2-remote:peer:thread",
      worktreePath,
      source: { remoteMachine: { nodeId: "peer", name: "Peer" } },
    }),
  ).toEqual({ selectedThreadWorktreePath: null, selectedThreadCwd: null });
});

it("does not use the project root while a worktree is being prepared", () => {
  expect(readWorktree({ id: "local", source: { workspaceMode: "worktree" }, worktreePath: null }).selectedThreadCwd).toBeNull();
});

it("refuses the host's root-derived effective cwd while a worktree is being prepared", () => {
  // The host card has no worktree path yet, so its effectiveCwd resolves to the project root.
  expect(
    readWorktree({
      id: "local",
      source: { workspaceMode: "worktree", effectiveCwd: "/Users/me/Developer/goat2_review" },
      worktreePath: null,
    }).selectedThreadCwd,
  ).toBeNull();
  expect(
    readWorktree({
      id: "local",
      source: { workspaceMode: "worktree", effectiveCwd: "/Users/me/Developer/goat2_review/" },
      worktreePath: "/Users/me/Developer/goat2_review",
    }).selectedThreadCwd,
  ).toBeNull();
});

it("keeps the detail worktree path first for cards from older hosts", () => {
  expect(
    readWorktree({ id: "local", source: {}, worktreePath: "/shell" }, "/detail").selectedThreadCwd,
  ).toBe("/detail");
});

it("prefers the host's effective cwd over the recorded worktree path", () => {
  expect(readWorktree({ id: "local", source: { workspaceMode: "worktree", effectiveCwd: "/actual" }, worktreePath: "/old" }).selectedThreadCwd).toBe("/actual");
});

it("uses the project root for a non-worktree thread", () => {
  expect(readWorktree({ id: "local", source: { workspaceMode: "local" }, worktreePath: null }).selectedThreadCwd).toBe("/Users/me/Developer/goat2_review");
});
