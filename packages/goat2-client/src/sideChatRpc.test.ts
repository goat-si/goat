import { describe, expect, it } from "vitest";
import { buildCreateSideChatCommand } from "./sideChatRpc.ts";

describe("sideChatRpc", () => {
  it("builds create_side_chat frames with optional title and prompt", () => {
    expect(buildCreateSideChatCommand({ threadId: "t-parent", title: "Side 1" })).toEqual({
      type: "create_side_chat",
      threadId: "t-parent",
      title: "Side 1",
    });
    expect(
      buildCreateSideChatCommand({
        threadId: "t-parent",
        title: "Side 2",
        prompt: "Summarize this diff",
      }),
    ).toEqual({
      type: "create_side_chat",
      threadId: "t-parent",
      title: "Side 2",
      prompt: "Summarize this diff",
    });
  });
});
