// The "Bots · N running" fold (D5, S2c-web): which cards it counts, what each row says, and the lineage walk the
// Threads list uses to keep bot conversations and their non-coding children out.
import { describe, expect, it } from "vitest";
import type { BotProfile } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { botWorkOwnerOf, inBotCodingFold, runningBotCodingRows, sameBotCodingRows } from "./botCodingFold.ts";

function card(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "user", title: id, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-01T10:00:00.000Z", epoch: "e1", appliedSeq: 0, cardSeq: 1, ...extra,
  } as ThreadCard;
}
const bot = (botId: string, name: string) => ({ botId, name } as unknown as BotProfile);
const parentOf = (threadId: string) => ({ threadId, byItemId: "item-1" }) as ThreadCard["parent"];
const launchedBy = (threadId: string, environmentId: string | null = null) =>
  ({ kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: null }) as NonNullable<ThreadCard["launchedBy"]>;
const keyed = (...cards: ThreadCard[]) => Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c]));

describe("inBotCodingFold", () => {
  it("counts only a bot's coding work with an active run", () => {
    expect(inBotCodingFold(card("a", { botWorkKind: "coding", activeRunId: "run-1" }))).toBe(true);
    expect(inBotCodingFold(card("b", { botWorkKind: "general", activeRunId: "run-1" }))).toBe(false);
    expect(inBotCodingFold(card("c", { activeRunId: "run-1" }))).toBe(false);
    expect(inBotCodingFold(card("d", { botWorkKind: "coding" }))).toBe(false);
    // The status string never decides it: a coding card marked running without an active run stays out.
    expect(inBotCodingFold(card("e", { botWorkKind: "coding", status: "running" }))).toBe(false);
    // Nor does a title or bot id that looks like coding work.
    expect(inBotCodingFold(card("fix the build in goat2", { botId: "scout", activeRunId: "run-1" }))).toBe(false);
    expect(inBotCodingFold(card("f", { botWorkKind: "coding", activeRunId: "run-1", archivedAt: "2026-12-01T11:00:00.000Z" }))).toBe(false);
  });
});

describe("runningBotCodingRows", () => {
  const scout = card("t-scout", { kind: "bot", botId: "scout", title: "Scout" });
  const running = card("t-code", { title: "Fix login", botWorkKind: "coding", activeRunId: "run-1", activeRunStartedAt: "2026-12-01T10:00:00.000Z", launchedBy: launchedBy("t-scout") });
  const remote = card("t-remote", {
    title: "Port parser", botWorkKind: "coding", activeRunId: "run-2", activeRunStartedAt: "2026-12-01T10:05:00.000Z",
    machine: { nodeId: "n-studio", name: "mac-studio" }, botId: "scout",
  });
  const cards = keyed(
    scout, running, remote,
    card("t-general", { botWorkKind: "general", activeRunId: "run-3", launchedBy: launchedBy("t-scout") }),
    card("t-unknown", { activeRunId: "run-4", launchedBy: launchedBy("t-scout") }),
    card("t-done", { botWorkKind: "coding", launchedBy: launchedBy("t-scout") }),
  );
  const bots = { scout: bot("scout", "Scout") };

  it("lists the running coding threads, newest run first, with the bot and machine they belong to", () => {
    expect(runningBotCodingRows(cards, bots)).toEqual([
      { key: threadKey("t-remote", remote.machine), title: "Port parser", botName: "Scout", machineName: "mac-studio" },
      { key: "t-code", title: "Fix login", botName: "Scout", machineName: null },
    ]);
  });

  it("is empty when no bot runs coding work", () => {
    expect(runningBotCodingRows(keyed(scout, card("t-done", { botWorkKind: "coding" })), bots)).toEqual([]);
  });

  it("keeps the previous rows when only unrelated cards changed", () => {
    const first = runningBotCodingRows(cards, bots);
    const next = runningBotCodingRows({ ...cards, "t-other": card("t-other") }, bots);
    expect(next).not.toBe(first);
    expect(sameBotCodingRows(first, next)).toBe(true);
    const { activeRunId: _ended, ...ended } = running;
    const finished = runningBotCodingRows({ ...cards, "t-code": ended as ThreadCard }, bots);
    expect(sameBotCodingRows(first, finished)).toBe(false);
  });
});

describe("botWorkOwnerOf", () => {
  const scout = card("t-scout", { kind: "bot", botId: "scout" });
  it("finds the nearest bot thread or classified bot work up the parent and launcher links", () => {
    const slack = card("t-slack", { launchedBy: launchedBy("t-scout") });
    const grandchild = card("t-grand", { parent: parentOf("t-slack") });
    const coding = card("t-code", { botWorkKind: "coding", launchedBy: launchedBy("t-scout") });
    const sub = card("t-sub", { parent: parentOf("t-code") });
    const cards = keyed(scout, slack, grandchild, coding, sub, card("t-user"));
    expect(botWorkOwnerOf(scout, cards)?.kind).toBe("bot");
    expect(botWorkOwnerOf(slack, cards)?.kind).toBe("bot");
    expect(botWorkOwnerOf(grandchild, cards)?.kind).toBe("bot");
    expect(botWorkOwnerOf(coding, cards)).toMatchObject({ kind: "coding", card: coding });
    expect(botWorkOwnerOf(sub, cards)).toMatchObject({ kind: "coding", card: coding });
    expect(botWorkOwnerOf(cards["t-user"]!, cards)).toBeNull();
  });

  it("follows a remote card's lineage on its own machine and stops on a cycle", () => {
    const m = { nodeId: "n-1", name: "lidge" };
    const remoteBot = card("t-bot", { kind: "bot", botId: "scout", machine: m });
    const remoteChild = card("t-child", { parent: parentOf("t-bot"), machine: m });
    // A local card with the same parent id is not that machine's child.
    const localChild = card("t-child-local", { parent: parentOf("t-bot") });
    const loopA = card("t-a", { parent: parentOf("t-b") });
    const loopB = card("t-b", { parent: parentOf("t-a") });
    const cards = keyed(remoteBot, remoteChild, localChild, loopA, loopB);
    expect(botWorkOwnerOf(remoteChild, cards)?.kind).toBe("bot");
    expect(botWorkOwnerOf(localChild, cards)).toBeNull();
    expect(botWorkOwnerOf(loopA, cards)).toBeNull();
  });

  it("follows a launcher on another machine by its environment id", () => {
    const m = { nodeId: "n-1", name: "lidge" };
    const remoteBot = card("t-bot", { kind: "bot", botId: "scout", machine: m });
    const launched = card("t-launched", { launchedBy: launchedBy("t-bot", "n-1") });
    expect(botWorkOwnerOf(launched, keyed(remoteBot, launched))?.kind).toBe("bot");
  });
});
