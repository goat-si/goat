import { expect, it } from "vitest";
import { hasUnseenCompletion } from "./threadListPriority.ts";

it("ignores a stopped latest run on an older server but retains earlier unread and manual marks", () => {
  const stopped = {
    latestRun: { completedAt: "2026-01-01T12:00:00Z", status: "interrupted" as const },
    lastVisitedAt: "2026-01-01T10:00:00Z",
  };
  const earlier = "2026-01-01T11:00:00Z";
  expect(hasUnseenCompletion(stopped)).toBe(false);
  expect(hasUnseenCompletion({ ...stopped, notificationCompletedAt: earlier })).toBe(true);
  const manual = { ...stopped, notificationCompletedAt: null, markedUnreadCompletionAt: earlier };
  expect(hasUnseenCompletion(manual)).toBe(true);
});
