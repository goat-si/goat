import { BotId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { describe, expect, it } from "vite-plus/test";

import {
  buildGoatBotFilesReplies,
  composeTaggedBotMessage,
  formatGoatBotAtHandle,
  goatBotChatItemType,
  hasGoatBotAtTag,
  selectActiveRosterBots,
  selectTopTagBarBots,
} from "./goatBotAtTag";
import {
  applyGoatBotSuggestion,
  detectGoatBotTrigger,
  goatBotSuggestions,
  type GoatBotTriggerSources,
} from "./goatBotComposerTriggers";

const ENV_ID = EnvironmentId.make("env-1");

function makeBot(
  overrides: Partial<Omit<BotProfile, "botId">> & { readonly botId: string; readonly name: string },
): BotProfile {
  return {
    botId: BotId.make(overrides.botId),
    role: overrides.role ?? "member",
    name: overrides.name,
    environmentId: overrides.environmentId ?? ENV_ID,
    sessionThreadId: overrides.sessionThreadId ?? ThreadId.make(`thr-${overrides.botId}`),
    state: overrides.state ?? "active",
    hidden: overrides.hidden,
    avatar: overrides.avatar ?? null,
    color: overrides.color,
    purpose: overrides.purpose ?? "",
    defaultModelSelection: null,
    defaultProjectId: null,
    createdAt: "2026-12-09T00:00:00Z",
    updatedAt: "2026-12-09T00:00:00Z",
  };
}

describe("goatBotAtTag", () => {
  it("formats ASCII, multi-word, leading-@, and Korean/Unicode bot handles cleanly", () => {
    expect(formatGoatBotAtHandle("Scout")).toBe("Scout");
    expect(formatGoatBotAtHandle("  GOAT Bot  ")).toBe("GOAT-Bot");
    expect(formatGoatBotAtHandle("@@Research Lead")).toBe("Research-Lead");
    expect(formatGoatBotAtHandle("리서치 봇")).toBe("리서치-봇");
    expect(formatGoatBotAtHandle("🚀!!!", "bot-rocket")).toBe("bot-rocket");
  });

  it("detects existing @handle tags with Unicode-safe token boundaries", () => {
    expect(hasGoatBotAtTag("@Scout check the build", "Scout")).toBe(true);
    expect(hasGoatBotAtTag("Please ask @scout, thanks", "Scout")).toBe(true);
    expect(hasGoatBotAtTag("@Scout-2 check the build", "Scout")).toBe(false);
    expect(hasGoatBotAtTag("email@Scout.com", "Scout")).toBe(false);
    expect(hasGoatBotAtTag("@리서치-봇 이거 확인해줘", "리서치-봇")).toBe(true);
    expect(hasGoatBotAtTag("안녕 (@리서치-봇) 확인", "리서치-봇")).toBe(true);
    expect(hasGoatBotAtTag("@리서치-봇2 확인", "리서치-봇")).toBe(false);
  });

  it("composes outgoing tagged messages without duplicating existing handles", () => {
    const scout = { botId: "bot-scout", name: "Scout" };
    const koBot = { botId: "bot-ko", name: "리서치 봇" };
    expect(composeTaggedBotMessage("check CI", null)).toBe("check CI");
    expect(composeTaggedBotMessage("   ", scout)).toBe("   ");
    expect(composeTaggedBotMessage("   ", scout, true)).toBe("@Scout");
    expect(composeTaggedBotMessage("check CI", scout)).toBe("@Scout check CI");
    expect(composeTaggedBotMessage("@Scout check CI", scout)).toBe("@Scout check CI");
    expect(composeTaggedBotMessage("ask @scout about CI", scout)).toBe("ask @scout about CI");
    expect(composeTaggedBotMessage("@Scout-2 check CI", scout)).toBe("@Scout @Scout-2 check CI");
    expect(composeTaggedBotMessage("요약해줘", koBot)).toBe("@리서치-봇 요약해줘");
    expect(composeTaggedBotMessage("@리서치-봇 요약해줘", koBot)).toBe("@리서치-봇 요약해줘");
  });

  it("filters deleted/hidden bots and orders other bots before current bot in top bar", () => {
    const main = makeBot({ botId: "main", role: "main", name: "GOAT Bot" });
    const scout = makeBot({ botId: "scout", name: "Scout" });
    const deleted = makeBot({ botId: "old", name: "Old", state: "deleted" });
    const hidden = makeBot({ botId: "hid", name: "Hidden", hidden: true });

    // Single active bot hides the top tag bar to preserve vertical space.
    expect(selectTopTagBarBots([main, deleted, hidden], "main")).toEqual([]);
    expect(selectActiveRosterBots([main, deleted, hidden]).map((b) => b.botId)).toEqual(["main"]);

    // Multiple active bots put other bots first, then current bot.
    expect(selectTopTagBarBots([main, scout, deleted, hidden], "main").map((b) => b.botId)).toEqual([
      "scout",
      "main",
    ]);
    expect(selectTopTagBarBots([main, scout], "scout").map((b) => b.botId)).toEqual([
      "main",
      "scout",
    ]);
  });

  it("keeps LegendList item type strictly structural", () => {
    expect(goatBotChatItemType({ kind: "unread", id: "unread-divider", count: 2 })).toBe("unread");
    expect(
      goatBotChatItemType({
        kind: "bot",
        id: "b1",
        createdAt: "2026-12-09T00:00:00Z",
        firstInGroup: true,
        groupPosition: "single",
        text: "hello",
        tone: "reply",
        proactive: false,
        replyTo: null,
        options: [],
      }),
    ).toBe("bot");
  });

  it("preserves streaming bot rows in lightweight file replies without cloning mutating text", () => {
    const rows: ReadonlyArray<GoatBotRow> = [
      {
        kind: "user",
        id: "u1",
        sendKey: null,
        requestKey: null,
        createdAt: "2026-12-09T00:00:00Z",
        firstInGroup: true,
        groupPosition: "single",
        text: "hi",
        delivery: { state: "sent" },
        showReceipt: false,
      },
      {
        kind: "bot",
        id: "b-done",
        createdAt: "2026-12-09T00:01:00Z",
        firstInGroup: true,
        groupPosition: "first",
        text: "Saved report.md",
        tone: "reply",
        proactive: false,
        replyTo: null,
        options: [],
      },
      {
        kind: "bot",
        id: "b-stream",
        createdAt: "2026-12-09T00:02:00Z",
        firstInGroup: false,
        groupPosition: "last",
        text: "streaming partial token...",
        tone: "reply",
        proactive: false,
        replyTo: null,
        options: [],
      },
    ];
    const entries = buildGoatBotFilesReplies(rows, new Set(["b-stream"]));
    expect(entries).toEqual([
      { id: "b-done", text: "Saved report.md", createdAt: "2026-12-09T00:01:00Z", streaming: false },
      { id: "b-stream", text: "", createdAt: "2026-12-09T00:02:00Z", streaming: true },
    ]);
  });
});

describe("goatBotComposerTriggers @bot suggestions", () => {
  const sources: GoatBotTriggerSources = {
    skills: [],
    providerCommands: [],
    bots: [
      { botId: "main", name: "GOAT Bot", role: "main", purpose: "General coordinator" },
      { botId: "scout", name: "Scout", role: "member", purpose: "CI and code reviews" },
      { botId: "ko", name: "리서치 봇", role: "member", purpose: "문서 조사" },
    ],
    machines: [{ environmentId: ENV_ID, label: "Studio Mac" }],
    threads: [
      {
        environmentId: ENV_ID,
        threadId: ThreadId.make("thr-1"),
        title: "Scout thread",
        updatedAt: "2026-12-09T00:00:00Z",
        machine: null,
      },
    ],
  };

  it("offers bots first on bare @ while still leaving room for machines and threads", () => {
    const trigger = detectGoatBotTrigger("@", 1);
    const items = goatBotSuggestions(trigger, sources, { canOpenModel: false });
    expect(items.slice(0, 2).map((item) => item.kind)).toEqual(["bot", "bot"]);
    expect(items.some((item) => item.kind === "machine")).toBe(true);
    expect(items.some((item) => item.kind === "thread")).toBe(true);
  });

  it("ranks matching bots ahead of machines and threads and inserts @handle cleanly", () => {
    const trigger = detectGoatBotTrigger("ask @sco", 8);
    expect(trigger).not.toBeNull();
    const items = goatBotSuggestions(trigger, sources, { canOpenModel: false });
    expect(items[0]).toMatchObject({
      id: "bot:scout",
      kind: "bot",
      botId: "scout",
      label: "@Scout",
      insert: "@Scout",
    });
    const applied = applyGoatBotSuggestion("ask @sco", trigger!, items[0]!);
    expect(applied).toEqual({ text: "ask @Scout ", cursor: 11 });
  });

  it("matches Korean bot names and purpose descriptions", () => {
    const trigger = detectGoatBotTrigger("@리서치", 4);
    const items = goatBotSuggestions(trigger, sources, { canOpenModel: false });
    expect(items[0]).toMatchObject({
      id: "bot:ko",
      kind: "bot",
      botId: "ko",
      insert: "@리서치-봇",
    });
  });
});
