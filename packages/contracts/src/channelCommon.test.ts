import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { ChannelMessageMeta, ChannelReplyAddress } from "./index.ts";

const decodeAddress = Schema.decodeUnknownSync(ChannelReplyAddress);
const decodeMeta = Schema.decodeUnknownSync(ChannelMessageMeta);

describe("channel address and metadata contract guards", () => {
  it("keeps Slack rootTs as string and rejects blank conversation ids, unknown kinds, and invalid memory UUIDs", () => {
    const slackAddress = {
      kind: "slack",
      connectionId: "slack-1",
      teamId: "T1",
      channelId: "C1",
      rootTs: "1760000000.000100",
    };
    expect(() => decodeAddress({ ...slackAddress, rootTs: 1760000000.0001 })).toThrow();
    expect(() =>
      decodeMeta({ conversationId: "  ", originKind: "goat", kind: "receipt" }),
    ).toThrow();
    expect(() =>
      decodeMeta({ conversationId: "conv-1", originKind: "goat", kind: "typing" }),
    ).toThrow();
    expect(() =>
      decodeMeta({
        conversationId: "conv",
        originKind: "goat",
        kind: "receipt",
        memory: { memorySpaceId: "invalid", environmentId: "env", memoryId: "invalid" },
      }),
    ).toThrow();
  });
});
