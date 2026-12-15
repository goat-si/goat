import { describe, expect, it } from "vite-plus/test";
import { threadListV2RowAccessibilityLabel } from "./thread-list-v2-label";

describe("thread list screen-reader label (#2394)", () => {
  it.each([
    {
      worktreePath: "/repos/my-tree",
      branch: "feature",
      label: "Thread, in worktree my-tree (feature)",
    },
    {
      worktreePath: "/home/dev/.goat2/worktrees/goat2/38ad751d-d84f-a82d-eac1-d8c789da2d91",
      branch: "dev",
      label: "Thread, in worktree goat2 (dev)",
    },
    {
      worktreePath: "D:/home/.t3/worktrees/goat2/goat-1234",
      branch: "goat/feature",
      label: "Thread, in worktree goat2 (goat/feature)",
    },
    { worktreePath: "C:\\", branch: "feature", label: "Thread, in a worktree (feature)" },
    { worktreePath: "C:\\", branch: null, label: "Thread, in a worktree" },
    { worktreePath: null, branch: "feature", label: "Thread" },
  ])("reads $worktreePath with branch $branch", ({ worktreePath, branch, label }) => {
    expect(
      threadListV2RowAccessibilityLabel({
        thread: { title: "Thread", worktreePath, branch },
        isRegeneratingTitle: false,
      }),
    ).toBe(label);
  });

  it("includes queued and title regeneration states in the label", () => {
    expect(
      threadListV2RowAccessibilityLabel({
        thread: { title: "Thread", worktreePath: null, branch: null },
        hasQueuedMessages: true,
        isRegeneratingTitle: true,
      }),
    ).toBe("Thread, messages queued to send, regenerating title");
  });

  it("includes the distinct local provider name", () => {
    expect(
      threadListV2RowAccessibilityLabel({
        thread: { title: "Thread", worktreePath: null, branch: null },
        isRegeneratingTitle: false,
        providerName: "Local ACP",
      }),
    ).toBe("Thread, Local ACP");
  });
});
