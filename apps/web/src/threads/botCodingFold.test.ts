// The "Bots · N running" fold (D5, S2c-web): which cards it counts, what each row says, and the lineage walk the
// Threads list uses to keep bot conversations and their non-coding children out.
import { describe, expect, it } from "vitest";
import type { BotProfile } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { botWorkOwnerOf, dispatchingBotOf, hiddenAsBotConversation, inBotCodingFold, runningBotCodingKeys, runningBotCodingRows, sameBotCodingRows } from "./botCodingFold.ts";

function card(id: string, extra: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "user", title: id, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-01T10:00:00.000Z", epoch: "e1", appliedSeq: 0, cardSeq: 1, ...extra,
  } as ThreadCard;
}
const bot = (botId: string, name: string, extra: Partial<BotProfile> = {}) => ({ botId, name, role: "member", sessionThreadId: "t-" + botId, ...extra } as unknown as BotProfile);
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
      { key: threadKey("t-remote", remote.machine), title: "Port parser", botId: "scout", botName: "Scout", botRole: "member", machineName: "mac-studio", projectName: null },
      { key: "t-code", title: "Fix login", botId: "scout", botName: "Scout", botRole: "member", machineName: null, projectName: null },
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

describe("the fold's shared membership (hold between turns)", () => {
  const scout = card("t-scout", { kind: "bot", botId: "scout" });
  const ended = card("t-code", { title: "Fix login", botWorkKind: "coding", launchedBy: launchedBy("t-scout") });
  const sub = card("t-sub", { parent: parentOf("t-code") });
  const cards = keyed(scout, ended, sub);

  it("keeps a held coding thread (run ended a moment ago) in the fold and its subagents out of the list", () => {
    const held = new Set(["t-code"]);
    expect(inBotCodingFold(ended)).toBe(false);
    expect(inBotCodingFold(ended, held)).toBe(true);
    expect(hiddenAsBotConversation(ended, cards, held)).toBe(true);
    expect(hiddenAsBotConversation(sub, cards, held)).toBe(true);
    expect(runningBotCodingRows(cards, { scout: bot("scout", "Scout") }, held).map((r) => r.key)).toEqual(["t-code"]);
    // Once the hold ends the fold has nothing, and the thread (with its subagents) stays out of the list: it is still
    // the bot's work, reached from the bot's Tasks (Bot Home), never Priority or Threads while bot conversations are hidden.
    expect(hiddenAsBotConversation(ended, cards, new Set())).toBe(true);
    expect(hiddenAsBotConversation(sub, cards, new Set())).toBe(true);
    expect(runningBotCodingRows(cards, { scout: bot("scout", "Scout") }, new Set())).toEqual([]);
  });

  it("never holds general work, archived work or a key with no card", () => {
    const general = card("t-g", { botWorkKind: "general", launchedBy: launchedBy("t-scout") });
    const archived = card("t-a", { botWorkKind: "coding", archivedAt: "2026-12-01T11:00:00.000Z" });
    const keys = new Set(["t-g", "t-a", "t-gone"]);
    expect(inBotCodingFold(general, keys)).toBe(false);
    expect(inBotCodingFold(archived, keys)).toBe(false);
    expect(runningBotCodingRows(keyed(general, archived), {}, keys)).toEqual([]);
  });

  it("running keys are sorted and reused per cards map", () => {
    const a = card("t-b", { botWorkKind: "coding", activeRunId: "r1" });
    const b = card("t-a", { botWorkKind: "coding", activeRunId: "r2" });
    const map = keyed(a, b);
    expect(runningBotCodingKeys(map)).toEqual(["t-a", "t-b"]);
    expect(runningBotCodingKeys(map)).toBe(runningBotCodingKeys(map));
  });
});

describe("dispatchingBotOf", () => {
  const main = bot("main", "GOAT", { role: "main", sessionThreadId: "t-main" } as Partial<BotProfile>);
  const xBot = bot("x", "X 담당관");
  const bots = { main, x: xBot };

  it("names the member bot whose thread launched the coding work", () => {
    const session = card("t-x", { kind: "bot", botId: "x" });
    const coding = card("t-code", { botWorkKind: "coding", launchedBy: launchedBy("t-x") });
    expect(dispatchingBotOf(coding, keyed(session, coding), bots)?.botId).toBe("x");
  });

  it("names the main bot when one of its general workers launched the work", () => {
    const session = card("t-main", { kind: "bot", botId: "main" });
    const worker = card("t-worker", { botWorkKind: "general", parent: parentOf("t-main") });
    const coding = card("t-code", { botWorkKind: "coding", launchedBy: launchedBy("t-worker") });
    expect(dispatchingBotOf(coding, keyed(session, worker, coding), bots)?.name).toBe("GOAT");
  });

  it("names the bot by its session thread when the launcher's card is not loaded", () => {
    const coding = card("t-code", { botWorkKind: "coding", launchedBy: launchedBy("t-x") });
    expect(dispatchingBotOf(coding, keyed(coding), bots)?.botId).toBe("x");
  });

  it("prefers the card's own bot id, and is null when nothing names a bot", () => {
    const coding = card("t-code", { botWorkKind: "coding", botId: "x", launchedBy: launchedBy("t-main") });
    expect(dispatchingBotOf(coding, keyed(coding), bots)?.botId).toBe("x");
    const orphan = card("t-o", { botWorkKind: "coding", launchedBy: launchedBy("t-nobody") });
    expect(dispatchingBotOf(orphan, keyed(orphan), bots)).toBeNull();
  });
});

describe("bot lineage with this machine's node id", () => {
  it("never walks another machine's launcher into this machine's same-id bot thread", () => {
    const peer = { nodeId: "peer", name: "Peer" };
    const localBot = card("t-scout", { kind: "bot", botId: "scout", title: "Scout" });
    // A person's thread on the peer, launched from "t-scout" on "studio" (not held): not this machine's bot's work.
    const foreign = card("t-foreign", { machine: peer, launchedBy: launchedBy("t-scout", "studio") });
    const cards = keyed(localBot, foreign);
    expect(botWorkOwnerOf(foreign, cards, "this-mac")).toBeNull();
    expect(hiddenAsBotConversation(foreign, cards, undefined, "this-mac")).toBe(false);
    const codingRun = card("t-code", { machine: peer, botWorkKind: "coding", activeRunId: "run-1", launchedBy: launchedBy("t-scout", "studio") });
    const bots = { scout: bot("scout", "Scout", { sessionThreadId: "t-scout-session" }) };
    expect(dispatchingBotOf(codingRun, keyed(localBot, codingRun), bots, "this-mac")).toBeNull();
    // Launched by this machine (its own node id): the bot's work, as before.
    const mine = card("t-mine", { machine: peer, launchedBy: launchedBy("t-scout", "this-mac") });
    expect(botWorkOwnerOf(mine, keyed(localBot, mine), "this-mac")?.card.id).toBe("t-scout");
  });
});

describe("finished bot coding work while bot conversations are hidden", () => {
  // The reported leak: five coding threads a bot launched on other machines sat in "Bots · 5 running", and each one moved
  // to Priority/Threads as its run ended. Only the host's kind decides; whether it runs does not.
  const peer = { nodeId: "n-peer", name: "lidge" };
  const remoteBot = card("t-scout", { kind: "bot", botId: "scout" });
  const done = card("t-remote-code", { machine: peer, botWorkKind: "coding", activeRunId: null, status: "idle", launchedBy: launchedBy("t-scout", "this-mac") });
  const failed = card("t-remote-failed", { machine: peer, botWorkKind: "coding", status: "failed", launchedBy: launchedBy("t-scout", "this-mac") });
  const asking = card("t-remote-asks", { machine: peer, botWorkKind: "coding", needsYou: { kind: "question" } as unknown as ThreadCard["needsYou"], launchedBy: launchedBy("t-scout", "this-mac") });
  const sub = card("t-remote-sub", { machine: peer, parent: parentOf("t-remote-code") });

  it("keeps a remote coding thread whose run ended (and its subagents) hidden after the hold, failed or asking too", () => {
    const cards = keyed(remoteBot, done, failed, asking, sub);
    for (const c of [done, failed, asking, sub]) expect(hiddenAsBotConversation(c, cards, new Set(), "this-mac")).toBe(true);
  });

  it("keeps it hidden when the launching bot's card is not loaded here: the thread's own kind is enough", () => {
    const cards = keyed(done, sub);
    expect(hiddenAsBotConversation(done, cards, new Set(), "this-mac")).toBe(true);
    expect(hiddenAsBotConversation(sub, cards, new Set(), "this-mac")).toBe(true);
  });

  it("still lists a person's own thread and a thread no bot's lineage reaches", () => {
    const mine = card("t-mine", { machine: peer });
    const mineSub = card("t-mine-sub", { machine: peer, parent: parentOf("t-mine") });
    const cards = keyed(remoteBot, mine, mineSub);
    expect(hiddenAsBotConversation(mine, cards, new Set(), "this-mac")).toBe(false);
    expect(hiddenAsBotConversation(mineSub, cards, new Set(), "this-mac")).toBe(false);
  });
});
