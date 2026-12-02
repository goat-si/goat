import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  selectedThread: null as null | Record<string, unknown>,
}));

vi.mock("./use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: harness.selectedThread,
    selectedThreadProject: { workspaceRoot: "/Users/me/Developer/goat2_review" },
  }),
}));
vi.mock("./use-thread-detail", () => ({ useSelectedThreadWorktreePath: () => null }));

import { useSelectedThreadWorktree } from "./use-selected-thread-worktree";

function readWorktree(thread: Record<string, unknown>) {
  harness.selectedThread = thread;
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
