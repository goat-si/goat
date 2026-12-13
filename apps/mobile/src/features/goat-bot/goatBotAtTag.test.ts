import { BotId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { describe, expect, it } from "vite-plus/test";

import {
  buildGoatBotFilesReplies,
  formatGoatBotAtHandle,
  goatBotChatItemType,
  selectActiveRosterBots,
  selectBotTriggerTargets,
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
    expect(formatGoatBotAtHandle("셔플")).toBe("셔플");
    expect(formatGoatBotAtHandle("🚀!!!", "bot-rocket")).toBe("bot-rocket");
  });

  it("filters deleted/hidden bots and orders other bots before current bot for composer triggers", () => {
    const main = makeBot({ botId: "main", role: "main", name: "GOAT Bot" });
    const scout = makeBot({ botId: "scout", name: "Scout", avatar: "squircle", color: "wheat" });
    const deleted = makeBot({ botId: "old", name: "Old", state: "deleted" });
    const hidden = makeBot({ botId: "hid", name: "Hidden", hidden: true });

    expect(selectBotTriggerTargets([main, deleted, hidden], "main").map((b) => b.botId)).toEqual([
      "main",
    ]);
    expect(selectActiveRosterBots([main, deleted, hidden]).map((b) => b.botId)).toEqual(["main"]);

    expect(
      selectBotTriggerTargets([main, scout, deleted, hidden], "main").map((b) => b.botId),
    ).toEqual(["scout", "main"]);
    expect(selectBotTriggerTargets([main, scout], "scout").map((b) => b.botId)).toEqual([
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
      { botId: "scout", name: "Scout", role: "member", avatar: "cloud", color: "ember", purpose: "CI and code reviews" },
      { botId: "ko", name: "셔플", role: "member", avatar: "squircle", color: "wheat", purpose: "문서 조사" },
      { botId: "main", name: "GOAT", role: "main", avatar: null, purpose: "General coordinator" },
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

  it("offers up to 3 bots first on bare @ while still leaving room for machines and threads", () => {
    const trigger = detectGoatBotTrigger("@", 1);
    const items = goatBotSuggestions(trigger, sources, { canOpenModel: false });
    expect(items.slice(0, 3).map((item) => item.kind)).toEqual(["bot", "bot", "bot"]);
    expect(items[0]?.bot).toMatchObject({ botId: "scout", avatar: "cloud", color: "ember" });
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
    const trigger = detectGoatBotTrigger("@셔플", 3);
    const items = goatBotSuggestions(trigger, sources, { canOpenModel: false });
    expect(items[0]).toMatchObject({
      id: "bot:ko",
      kind: "bot",
      botId: "ko",
      label: "@셔플",
      insert: "@셔플",
      bot: { botId: "ko", avatar: "squircle", color: "wheat" },
    });
  });
});
