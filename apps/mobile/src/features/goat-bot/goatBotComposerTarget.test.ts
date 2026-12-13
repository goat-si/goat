import { describe, expect, it } from "vite-plus/test";

import { extractBotMentions } from "./goatBotComposerTarget";

const bots = [
  { botId: "goat", name: "GOAT", role: "main" as const },
  { botId: "shuffle", name: "셔플", role: "member" as const },
  { botId: "new-bot", name: "New bot", role: "member" as const },
];

describe("extractBotMentions", () => {
  it("extracts one or more active bots tagged inline in appearance order, deduplicated", () => {
    expect(extractBotMentions("@셔플 요약해줘", bots)).toEqual([
      { botId: "shuffle", name: "셔플" },
    ]);
    expect(extractBotMentions("@New-bot 그리고 @셔플 둘이 확인하고 @셔플 정리해줘", bots)).toEqual([
      { botId: "new-bot", name: "New bot" },
      { botId: "shuffle", name: "셔플" },
    ]);
    expect(extractBotMentions("이거 @셔플한테 물어봐줘", bots)).toEqual([
      { botId: "shuffle", name: "셔플" },
    ]);
    expect(extractBotMentions("(@GOAT) 상태 알려줘", bots)).toEqual([
      { botId: "goat", name: "GOAT" },
    ]);
  });

  it("ignores unknown handles, email addresses, and inline code spans", () => {
    expect(extractBotMentions("@ghost hi", bots)).toEqual([]);
    expect(extractBotMentions("mail jun@lidgeai.com or foo@셔플.com", bots)).toEqual([]);
    expect(extractBotMentions("check `@셔플` in code", bots)).toEqual([]);
    expect(extractBotMentions("```ts\n@셔플\n@New-bot\n```", bots)).toEqual([]);
    expect(extractBotMentions("plain message without mentions", bots)).toEqual([]);
  });
});
