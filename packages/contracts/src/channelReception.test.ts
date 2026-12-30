import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { ChannelReceptionAction, ChannelReceptionResult } from "./index.ts";

const decode = Schema.decodeUnknownSync(ChannelReceptionResult);
const decodeAction = Schema.decodeUnknownSync(ChannelReceptionAction);

describe("reception result security and contract guards", () => {
  it("rejects unauthorized actions, empty replies, and incomplete move/answer actions", () => {
    expect(() =>
      decode({ replyText: "Okay.", action: { type: "run_shell", command: "ls" } }),
    ).toThrow();
    expect(() => decode({ replyText: "  ", action: { type: "report_only" } })).toThrow();
    for (const action of [
      { type: "answer_question", taskId: "task-1" },
      { type: "move_task", taskId: "task-1" },
      { type: "move_task", host: "mini" },
      { type: "move_task", taskId: "task-1", host: "  " },
    ]) {
      expect(() => decodeAction(action)).toThrow();
    }
    const legacy = {
      replyText: "Okay.",
      remember: "Reply in Korean.",
      action: { type: "report_only" },
    };
    expect(decode(legacy)).toEqual(legacy);
  });
});
