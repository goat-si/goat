import { BotId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  createConversationLeases,
  goatBotConversation,
  resolveGoatBotTarget,
  type ConversationTarget,
  type GoatBotConversationReads,
} from "./prepare-conversation";

const env = EnvironmentId.make("environment-1");
const thread = (id: string) => ThreadId.make(id);

function harness(options?: { refuse?: (target: ConversationTarget) => boolean }) {
  const opened: string[] = [];
  const released: string[] = [];
  const timers = new Map<number, () => void>();
  let nextTimer = 0;
  const leases = createConversationLeases({
    holdMs: 10_000,
    open: (target) => {
      if (options?.refuse?.(target)) return null;
      opened.push(target.threadId);
      return () => released.push(target.threadId);
    },
    setTimer: (run) => {
      nextTimer += 1;
      timers.set(nextTimer, run);
      return nextTimer;
    },
    clearTimer: (timer) => timers.delete(timer as number),
  });
  return {
    leases,
    opened,
    released,
    expireAll: () => {
      for (const run of [...timers.values()]) run();
    },
    held: () => leases.held().map((lease) => lease.target.threadId),
  };
}

describe("createConversationLeases", () => {
  it("coalesces duplicate taps on one conversation into one load", () => {
    const h = harness();
    const first = h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    const second = h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    expect(second).toBe(first);
    expect(h.opened).toEqual(["a"]);
    expect(first?.held).toBe(true);
  });

  it("treats a thread and a bot showing the same conversation as one lease", () => {
    const h = harness();
    h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    h.leases.prepare({ destination: "bot", environmentId: env, botId: "main", chatThreadId: thread("a") });
    expect(h.opened).toEqual(["a"]);
    expect(h.held()).toEqual(["a"]);
  });

  it("holds at most two conversations and releases the oldest tap first", () => {
    const h = harness();
    h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("b") });
    // A repeated tap makes "a" the newest, so "b" goes when a third conversation opens.
    h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    h.leases.prepare({ destination: "bot", environmentId: env, chatThreadId: thread("c") });
    expect(h.released).toEqual(["b"]);
    expect(h.held()).toEqual(["a", "c"]);
  });

  it("prepares nothing for a stale generation once a newer tap was prepared", () => {
    const h = harness();
    const older = h.leases.nextGeneration();
    const newer = h.leases.nextGeneration();
    expect(
      h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("b"), generation: newer }),
    ).not.toBeNull();
    expect(h.leases.isStale(older)).toBe(true);
    expect(
      h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a"), generation: older }),
    ).toBeNull();
    expect(h.opened).toEqual(["b"]);
  });

  it("lets a newer tap that resolves no conversation still outdate an older pending one", () => {
    const h = harness();
    const older = h.leases.nextGeneration();
    expect(h.leases.prepare({ destination: "bot", environmentId: env, botId: "gone" })).toBeNull();
    expect(
      h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a"), generation: older }),
    ).toBeNull();
    expect(h.opened).toEqual([]);
  });

  it("never borrows another conversation for a bot without a resolved chat", () => {
    const h = harness();
    h.leases.prepare({ destination: "bot", environmentId: env, chatThreadId: thread("main") });
    expect(h.leases.prepare({ destination: "bot", environmentId: env, botId: "member-1" })).toBeNull();
    expect(h.opened).toEqual(["main"]);
  });

  it("records nothing when opening is refused, so a later prepare opens it", () => {
    let refuse = true;
    const h = harness({ refuse: () => refuse });
    expect(h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") })).toBeNull();
    refuse = false;
    expect(h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") })).not.toBeNull();
    expect(h.opened).toEqual(["a"]);
  });

  it("releases an unclaimed conversation when its hold expires, and cancel is idempotent", () => {
    const h = harness();
    const a = h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("a") });
    const b = h.leases.prepare({ destination: "thread", environmentId: env, threadId: thread("b") });
    b?.cancel();
    b?.cancel();
    expect(h.released).toEqual(["b"]);
    expect(b?.held).toBe(false);
    h.expireAll();
    expect(h.released).toEqual(["b", "a"]);
    expect(a?.held).toBe(false);
    expect(h.held()).toEqual([]);
  });
});

const home = EnvironmentId.make("home-computer");
const memberComputer = EnvironmentId.make("member-computer");
const mainThread = ThreadId.make("main-bot-thread");

function bot(overrides: Partial<BotProfile> & Pick<BotProfile, "botId" | "role">): BotProfile {
  return {
    name: "Bot",
    avatar: null,
    purpose: "",
    defaultModelSelection: null,
    defaultProjectId: null,
    environmentId: home,
    sessionThreadId: ThreadId.make(String(overrides.botId) + "-thread"),
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    ...overrides,
  } as BotProfile;
}

const researcher = bot({ botId: BotId.make("researcher"), role: "member", environmentId: memberComputer });

function goatBotReads(overrides: Partial<GoatBotConversationReads> = {}): GoatBotConversationReads {
  return {
    mainBotRef: () => ({ environmentId: home, threadId: mainThread }) as never,
    homeEnvironmentId: () => home,
    membersSupported: () => true,
    keptBots: () => [bot({ botId: BotId.make("main"), role: "main", sessionThreadId: mainThread }), researcher],
    ...overrides,
  };
}

describe("goatBotConversation", () => {
  it("resolves the main bot to its saved conversation", () => {
    expect(goatBotConversation({}, goatBotReads())).toEqual({
      destination: "bot",
      environmentId: home,
      chatThreadId: mainThread,
    });
  });

  it("does not prepare a same-id member on another computer after a cached tap", () => {
    expect(goatBotConversation({ botId: "researcher", rosterEnvironmentId: "other" }, goatBotReads())).toBeNull();
  });

  it("resolves a named member to its own conversation on its own computer", () => {
    expect(goatBotConversation({ botId: "researcher" }, goatBotReads())).toEqual({
      destination: "bot",
      environmentId: memberComputer,
      botId: "researcher",
      chatThreadId: ThreadId.make("researcher-thread"),
    });
  });

  it.each([
    ["unknown", goatBotReads()],
    ["deleted", goatBotReads({ keptBots: () => [{ ...researcher, botId: BotId.make("ghost"), state: "deleted" }] })],
    ["unsupported", goatBotReads({ membersSupported: () => false })],
    ["unread", goatBotReads({ keptBots: () => null })],
    ["homeless", goatBotReads({ homeEnvironmentId: () => null })],
  ])("never resolves a %s member to the main bot's conversation", (_case, reads) => {
    expect(goatBotConversation({ botId: "ghost" }, reads)).toBeNull();
  });

  it("resolves nothing while preferences load, for a task, or when another chat tab may show", () => {
    expect(goatBotConversation({}, goatBotReads({ mainBotRef: () => undefined }))).toBeNull();
    expect(goatBotConversation({ taskId: "task-1" }, goatBotReads())).toBeNull();
    const tabbed = { ...researcher, chatTabs: [{ threadId: ThreadId.make("tab-2") }] };
    expect(
      goatBotConversation({ botId: "researcher" }, goatBotReads({ keptBots: () => [tabbed] })),
    ).toBeNull();
    const closedTab = { ...researcher, chatTabs: [{ threadId: ThreadId.make("tab-2"), closedAt: "2026-12-02T00:00:00.000Z" }] };
    expect(
      goatBotConversation({ botId: "researcher" }, goatBotReads({ keptBots: () => [closedTab] })),
    ).not.toBeNull();
  });

  it("fails closed on standalone main and cross-computer member destination when canReadStandalone rejects", () => {
    // Standalone main with keptBots=null and unreadable home (refused/removed/stale) must NOT prepare botRef.
    expect(
      goatBotConversation(
        {},
        goatBotReads({
          keptBots: () => null,
          canReadStandalone: () => false,
        } as Partial<GoatBotConversationReads>),
      ),
    ).toBeNull();

    // Standalone member whose roster host A is readable, but actual member.environmentId B is denied, must NOT prepare B.
    expect(
      goatBotConversation(
        { botId: "researcher" },
        goatBotReads({
          canReadStandalone: (envId: EnvironmentId) => envId !== memberComputer,
        } as Partial<GoatBotConversationReads>),
      ),
    ).toBeNull();
  });

  it("never falls back to legacy mainBotRef while a pooled fleet is waiting/refused, and resolves live pooled main/member only when authorized", () => {
    const poolHub = EnvironmentId.make("pool-hub");
    const poolMain = bot({
      botId: BotId.make("hub-main"),
      role: "main",
      environmentId: poolHub,
      sessionThreadId: ThreadId.make("hub-main-thread"),
    });
    const poolMember = bot({
      botId: BotId.make("scout"),
      role: "member",
      environmentId: poolHub,
      sessionThreadId: ThreadId.make("hub-scout-thread"),
    });
    const liveRoute = {
      environmentId: poolHub,
      sourceId: poolHub,
      owner: {
        clusterId: "cluster-1",
        nodeId: poolHub,
        generation: 1,
        rosterRevision: 1,
        roster: { main: "hub-main", scout: "scout" },
      },
    };

    // Waiting/refused pool route (null) MUST return null and never leak legacy mainBotRef.
    expect(
      goatBotConversation(
        {},
        goatBotReads({
          poolRoute: () => null,
        } as Partial<GoatBotConversationReads>),
      ),
    ).toBeNull();

    // Live pool route resolves main and member from livePoolBots when canOperateBot is true.
    const pooledReads = goatBotReads({
      poolRoute: () => liveRoute,
      canOperateBot: () => true,
      livePoolBots: () => [poolMain, poolMember],
    } as Partial<GoatBotConversationReads>);
    expect(goatBotConversation({}, pooledReads)).toEqual({
      destination: "bot",
      environmentId: poolHub,
      chatThreadId: ThreadId.make("hub-main-thread"),
    });
    expect(goatBotConversation({ botId: "scout" }, pooledReads)).toEqual({
      destination: "bot",
      environmentId: poolHub,
      botId: "scout",
      chatThreadId: ThreadId.make("hub-scout-thread"),
    });
    // Cross-computer rosterEnvironmentId mismatch or denied canOperateBot fails closed.
    expect(goatBotConversation({ botId: "scout", rosterEnvironmentId: "other" }, pooledReads)).toBeNull();
    expect(
      goatBotConversation(
        {},
        goatBotReads({
          poolRoute: () => liveRoute,
          canOperateBot: () => false,
          livePoolBots: () => [poolMain, poolMember],
        } as Partial<GoatBotConversationReads>),
      ),
    ).toBeNull();
    // Unsettled livePoolBots (null) fails closed with zero legacy fallback.
    expect(
      goatBotConversation(
        {},
        goatBotReads({
          poolRoute: () => liveRoute,
          canOperateBot: () => true,
          livePoolBots: () => null,
        } as Partial<GoatBotConversationReads>),
      ),
    ).toBeNull();
  });

  it("resolveGoatBotTarget resolves multi-chat and task routes on cross-computer member B independently of lease eligibility", () => {
    const computerA = EnvironmentId.make("comp-a");
    const computerB = EnvironmentId.make("comp-b");
    const multiChatMemberOnB = {
      ...bot({
        botId: BotId.make("scout"),
        role: "member",
        environmentId: computerB,
        sessionThreadId: ThreadId.make("scout-thread"),
      }),
      chatTabs: [{ threadId: ThreadId.make("scout-chat-2") }],
    } as BotProfile;
    let refusedB = false;
    const reads = goatBotReads({
      homeEnvironmentId: () => computerA,
      keptBots: (env) => (env === computerA ? [multiChatMemberOnB] : null),
      canReadStandalone: (env) => !(refusedB && env === computerB),
    });

    // Multi-chat member does not prepare a speculative lease, yet target resolution STILL knows computer B.
    expect(goatBotConversation({ botId: "scout" }, reads)).toBeNull();
    expect(resolveGoatBotTarget({ botId: "scout" }, reads)).toEqual({
      kind: "resolved",
      environmentId: computerB,
      threadId: ThreadId.make("scout-thread"),
    });
    expect(resolveGoatBotTarget({ botId: "scout", taskId: "task-1" }, reads)).toEqual({
      kind: "resolved",
      environmentId: computerB,
      threadId: ThreadId.make("scout-thread"),
    });

    // Refusing destination B immediately blocks target resolution for both single-chat and multi-chat/task routes.
    refusedB = true;
    expect(resolveGoatBotTarget({ botId: "scout" }, reads)).toEqual({ kind: "blocked" });
    expect(resolveGoatBotTarget({ botId: "scout", taskId: "task-1" }, reads)).toEqual({ kind: "blocked" });
  });
});

