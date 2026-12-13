import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { pickComposerTarget, readTypedBotAddress } from "./goatBotComposerTarget";

const bots = [
  { botId: "goat", name: "GOAT", role: "main" as const },
  { botId: "shuffle", name: "셔플", role: "member" as const },
  { botId: "new-bot", name: "New bot", role: "member" as const },
];
const machines = [{ environmentId: EnvironmentId.make("studio"), label: "Mac Studio" }];

describe("readTypedBotAddress", () => {
  it("addresses a hand-typed leading @handle to that bot and drops the handle from the message", () => {
    expect(readTypedBotAddress("@셔플 요약해줘", bots, "goat")).toEqual({
      kind: "bot",
      target: { botId: "shuffle", name: "셔플" },
      text: "요약해줘",
    });
    expect(readTypedBotAddress("  @New-bot, hi", bots, "goat")).toMatchObject({
      kind: "bot",
      target: { botId: "new-bot" },
      text: "hi",
    });
    expect(readTypedBotAddress("@goat hello", bots, "shuffle")).toMatchObject({ kind: "bot", target: { botId: "goat" } });
  });

  it("keeps the chat's own bot, a machine mention and text without a leading handle as written", () => {
    expect(readTypedBotAddress("@GOAT hi", bots, "goat")).toEqual({ kind: "none" });
    expect(readTypedBotAddress("@Mac-Studio check disk", bots, "goat", machines)).toEqual({ kind: "none" });
    expect(readTypedBotAddress("ask @셔플 later", bots, "goat")).toEqual({ kind: "none" });
    expect(readTypedBotAddress("@src/App.tsx why", bots, "goat")).toEqual({ kind: "none" });
    expect(readTypedBotAddress("@", bots, "goat")).toEqual({ kind: "none" });
  });

  it("reports a handle no active bot answers to instead of sending it to the current bot", () => {
    expect(readTypedBotAddress("@ghost hi", bots, "goat", machines)).toEqual({ kind: "unknown", handle: "@ghost" });
  });
});

describe("pickComposerTarget", () => {
  it("targets another bot and clears the target for the chat's own bot", () => {
    expect(pickComposerTarget("shuffle", bots, "goat")).toEqual({ botId: "shuffle", name: "셔플" });
    expect(pickComposerTarget("goat", bots, "goat")).toBeNull();
    expect(pickComposerTarget("gone", bots, "goat")).toBeNull();
  });
});
