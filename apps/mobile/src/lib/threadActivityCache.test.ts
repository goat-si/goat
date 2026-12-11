import { MessageId, RunId, TurnItemId, type OrchestrationV2TurnItem } from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { buildThreadFeed } from "./threadActivity";
import { assistantMessage, command, projected, userMessage } from "./threadActivity.testkit";

it("reuses cached projected feed entries across load-earlier position renumbering", () => {
  const olderPrompt: OrchestrationV2TurnItem = {
    ...userMessage(),
    id: TurnItemId.make("older-prompt"),
    messageId: MessageId.make("older-prompt"),
    runId: RunId.make("run-0"),
    text: "Earlier question",
  };
  const promptItem = userMessage();
  const commandItem = command("2026-06-20T00:00:02.000Z");
  const replyItem = assistantMessage("2026-06-20T00:00:03.000Z");

  const initialRows = [
    projected(promptItem, 0),
    projected(commandItem, 1),
    projected(replyItem, 2),
  ];
  const initialFeed = buildThreadFeed(initialRows);

  // Simulate load-earlier prepend cloning wrapper rows with shifted positions.
  const prependedRows = [
    projected(olderPrompt, 0),
    ...initialRows.map((row, index) => ({ ...row, position: index + 1 })),
  ];
  const prependedFeed = buildThreadFeed(prependedRows);

  expect(prependedFeed[1]).toBe(initialFeed[0]);
  expect(prependedFeed[3]).toBe(initialFeed[2]);
  const initialActivity =
    initialFeed[1]?.type === "activity-group" ? initialFeed[1].activities[0] : undefined;
  const prependedActivity =
    prependedFeed[2]?.type === "activity-group" ? prependedFeed[2].activities[0] : undefined;
  expect(initialActivity).toBeDefined();
  expect(prependedActivity).toBe(initialActivity);

  // Changing projected wrapper metadata (visibility/sourceThreadId/sourceItemId) invalidates the hit.
  const changedVisibilityFeed = buildThreadFeed([
    { ...initialRows[0]!, position: 5, visibility: "inherited" },
  ]);
  expect(changedVisibilityFeed[0]).not.toBe(initialFeed[0]);
  expect(
    changedVisibilityFeed[0]?.type === "message"
      ? changedVisibilityFeed[0].message.visibility
      : null,
  ).toBe("inherited");
});
