import { RuntimeRequestId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vitest";

import {
  notificationChildThreadId,
  presentPendingBackgroundWork,
  presentProviderGoal,
} from "./threadExecution.ts";

it("question notifications do not masquerade as child-thread navigation", () => {
  const childThreadId = ThreadId.make("child");
  expect(
    notificationChildThreadId({
      kind: "question",
      threadId: childThreadId,
      requestId: RuntimeRequestId.make("question"),
      humanRequired: false,
    }),
  ).toBeUndefined();
  expect(notificationChildThreadId({ kind: "subagent", childThreadId })).toBe(childThreadId);
  expect(notificationChildThreadId({ kind: "delegated_task", taskIds: [], childThreadId })).toBe(
    childThreadId,
  );
});

describe("presentProviderGoal", () => {
  it("rolls token counts that round to 1000k over to 1m", () => {
    const usage = (tokensUsed: number) =>
      presentProviderGoal(
        { objective: "Ship the feature", status: "active", tokensUsed, tokenBudget: 2_000_000 },
        true,
      ).usage;
    expect(usage(999_499)).toBe("999k / 2m tokens");
    expect(usage(999_500)).toBe("1m / 2m tokens");
    expect(usage(999_999)).toBe("1m / 2m tokens");
    expect(usage(1_000_000)).toBe("1m / 2m tokens");
    expect(
      presentProviderGoal(
        {
          objective: "Ship the feature",
          status: "paused",
          tokensUsed: 999_500,
          tokenBudget: 999_500,
        },
        false,
      ).usage,
    ).toBe("1m / 1m tokens");
  });
});

describe("presentPendingBackgroundWork", () => {
  it("clarifies named waiting monitors and running commands (#28969)", () => {
    expect(
      presentPendingBackgroundWork([
        { taskId: "1", kind: "monitor", description: "Check build", awaited: true },
      ])?.title,
    ).toBe("Waiting · Check build");
    expect(
      presentPendingBackgroundWork([{ taskId: "2", kind: "command", description: "git status" }])
        ?.title,
    ).toBe("Running · git status");
  });
  it("names a command by its script rather than its shell (#28446)", () => {
    const presentation = presentPendingBackgroundWork([
      {
        taskId: "call_1",
        kind: "command",
        description: `/bin/zsh -lc "mv a.ts b.ts\ncat > b.ts <<'EOF'\nexport {};\nEOF"`,
      },
    ]);
    expect(presentation?.items[0]?.label).toBe("mv a.ts b.ts\ncat > b.ts <<'EOF'\nexport {};\nEOF");
  });
});
