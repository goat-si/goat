import { describe, expect, it } from "vitest";
import { botPreviewLine, botIdOfSessionThread, botRows, botSessionThreadIdOf, botTaskBucket, compareBotTasks, sortBotTasks, workerThreads, runningCardCounts } from "./cardSelectors.ts";
import { publishCardRevision } from "@goat2/client/card-sync";
import { emptyState, type HostState } from "./store.ts";
import type { ThreadCard } from "./wire.ts";
import { threadKey } from "./threadIdentity.ts";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

/** A host whose roster answer is complete (cards_caught_up): a session card without a profile has its own row. */
function stateWith(cards: ThreadCard[]): HostState {
  const map: Record<string, ThreadCard> = {};
  for (const c of cards) map[c.id] = c;
  return { ...emptyState(), cards: map, cardsCaughtUp: true };
}

it("does not read unrelated cards when updating an existing worker", () => {
  const parent = { threadId: "owner", byItemId: "1" };
  const old = stateWith([makeCard("a", { parent }), makeCard("unrelated")]);
  workerThreads(old, "owner");
  const cards = { ...old.cards, a: makeCard("a", { parent, status: "running" }) };
  publishCardRevision(old.cards, cards, new Set(["a"]));
  Object.defineProperty(cards, "unrelated", { get: () => { throw new Error("unrelated card read"); } });
  expect(workerThreads({ ...old, cards }, "owner").map(card => card.status)).toEqual(["running"]);
});

it("matches a full worker rebuild across 200 randomized revisions", () => {
  let state = stateWith([]);
  let seed = 7248;
  const rand = () => { seed = (seed * 1664525 + 1013904223) >>> 0; return seed >>> 8; };
  for (let step = 0; step < 200; step++) {
    const id = `t${rand() % 25}`;
    const cards = { ...state.cards };
    if (rand() % 5 === 0) delete cards[id];
    else cards[id] = makeCard(id, {
      parent: { threadId: `p${rand() % 4}`, byItemId: "x" },
      status: rand() % 2 ? "running" : "idle",
      archivedAt: rand() % 7 === 0 ? "2026-01-01T00:00:00Z" : null,
      updatedAt: `2026-12-01T10:${String(rand() % 60).padStart(2, "0")}:00Z`,
    });
    publishCardRevision(state.cards, cards, new Set([id]));
    state = { ...state, cards };
    for (let p = 0; p < 4; p++) {
      expect(workerThreads(state, `p${p}`)).toEqual(workerThreads({ ...state, cards: { ...cards } }, `p${p}`));
    }
  }
});

it("keeps stable card order when an equal-id worker moves to a parent", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const first = makeCard("same", { machine });
  const launchedBy = { kind: "launch", threadId: "owner", environmentId: "goat2-local", environmentLabel: null, threadTitle: null } as const;
  const second = makeCard("same", { machine: { nodeId: "peer2", name: "Peer 2" }, launchedBy });
  const cards = { [threadKey(first.id, first.machine)]: first, [threadKey(second.id, second.machine)]: second };
  const state = { ...emptyState(), cards };
  workerThreads(state, "owner");
  const key = threadKey(first.id, first.machine);
  const next = { ...cards, [key]: { ...first, launchedBy } };
  publishCardRevision(cards, next, new Set([key]));
  expect(workerThreads({ ...state, cards: next }, "owner")).toEqual(workerThreads({ ...state, cards: { ...next } }, "owner"));
});

it("updates running counts from the published delta without reading unchanged cards", () => {
  const previous = { a: makeCard("a", { status: "running" }), b: makeCard("b") };
  expect(runningCardCounts(previous)).toEqual({ running: 1, local: 1 });
  const next = { ...previous, b: makeCard("b", { status: "running", machine: { nodeId: "remote", name: "Remote" } }) };
  publishCardRevision(previous, next, new Set(["b"]));
  Object.defineProperty(next, "a", { get: () => { throw new Error("unchanged card read"); } });
  expect(runningCardCounts(next)).toEqual({ running: 2, local: 1 });
});

it("updates running counts for removals and transitions", () => {
  const a = makeCard("a", { status: "running" });
  const b = makeCard("b", { status: "running", machine: { nodeId: "remote", name: "Remote" } });
  const first = { a, b };
  expect(runningCardCounts(first)).toEqual({ running: 2, local: 1 });
  const second = { b: makeCard("b") };
  publishCardRevision(first, second, new Set(["a", "b"]));
  expect(runningCardCounts(second)).toEqual({ running: 0, local: 0 });
});

describe("botRows before the host's roster answer is complete (desktop update, owner 2026-12-18)", () => {
  const profile = { botId: "b-7", name: "Atlas", purpose: "Runs my week", role: "main" as const, sessionThreadId: "t-7", face: { shape: "hex", color: "moss", goat: false }, defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } };
  const session = makeCard("t-7", { kind: "bot", botId: "b-7", title: "GOAT" });

  it("makes no stand-in row from a session card whose profile has not arrived", () => {
    const recovering: HostState = { ...emptyState(), cards: { [session.id]: session } };
    expect(recovering.cardsCaughtUp).toBe(false);
    expect(botRows(recovering)).toEqual([]);
    // Routing still finds the session (a send waits for caught-up anyway; it must not lose its thread).
    expect(botSessionThreadIdOf(recovering, "b-7")).toBe("t-7");
    expect(botIdOfSessionThread(recovering, "t-7")).toBe("b-7");
  });

  it("shows the configured bot as soon as its profile arrives, before and after caught-up alike", () => {
    const withProfile: HostState = { ...emptyState(), cards: { [session.id]: session }, bots: { "b-7": profile } };
    const before = botRows(withProfile);
    expect(before).toHaveLength(1);
    expect(before[0]).toMatchObject({ botId: "b-7", name: "Atlas", purpose: "Runs my week", role: "main", face: profile.face, threadId: "t-7", card: session });
    expect(botRows(withProfile)).toBe(before);
    expect(botRows({ ...withProfile, cardsCaughtUp: true })).toEqual(before);
  });

  it("keeps the card-only row once the answer is complete, and drops it again while a new answer is under way", () => {
    const settled: HostState = { ...emptyState(), cards: { [session.id]: session }, cardsCaughtUp: true };
    expect(botRows(settled)).toMatchObject([{ botId: "b-7", name: "GOAT", face: null, threadId: "t-7" }]);
    expect(botRows({ ...settled, cardsCaughtUp: false })).toEqual([]);
  });
});

describe("cardSelectors workerThreads & bot task priority", () => {
  it("dates a bot by the last message or run of its open chats", () => {
    const bot = {
      botId: "x", sessionThreadId: "s", name: "Irene", purpose: "", role: "member" as const, face: { shape: "circle", color: "#555", goat: false },
      defaultModelSelection: { instanceId: "codex", model: "test" },
      chatTabs: [{ threadId: "tab" }, { threadId: "closed", closedAt: "2026-12-24T00:00:00Z" }, { threadId: "archived" }, { threadId: "missing" }],
    };
    const chat = (id: string, patch: Partial<ThreadCard>) => makeCard(id, { kind: "bot", botId: "x", ...patch });
    const updatedAt = (...cards: ThreadCard[]) => botRows({ ...stateWith(cards), bots: { x: bot } })[0]?.updatedAt;
    const session = chat("s", { lastActivityAt: "2026-12-14T09:00:00Z", updatedAt: "2026-12-14T09:00:01Z" });
    expect(updatedAt()).toBeNull();
    expect(updatedAt(session)).toBe("2026-12-14T09:00:00Z");
    // A rename or a pin writes a log line, which moves the card's updatedAt alone.
    expect(updatedAt({ ...session, title: "Renamed", updatedAt: "2026-12-24T13:00:00Z" })).toBe("2026-12-14T09:00:00Z");
    // Cards an older host folded have no lastActivityAt.
    expect(updatedAt(chat("s", { updatedAt: "2026-12-14T10:00:00Z" }))).toBe("2026-12-14T10:00:00Z");
    expect(updatedAt(session, chat("tab", { lastActivityAt: "2026-12-24T13:34:00Z" }))).toBe("2026-12-24T13:34:00Z");
    // A chat nobody wrote to yet: a new model moves its updatedAt, and an empty tab is no message.
    const unused = chat("s", { createdAt: "2026-12-10T09:00:00Z", updatedAt: "2026-12-24T13:00:00Z" });
    expect(updatedAt(unused)).toBe("2026-12-10T09:00:00Z");
    expect(updatedAt(unused, chat("tab", { createdAt: "2026-12-24T13:00:00Z", updatedAt: "2026-12-24T13:00:00Z" }))).toBe("2026-12-10T09:00:00Z");
    expect(updatedAt(chat("s", { lastActivityAt: "soon" }), chat("tab", { lastActivityAt: "2026-12-24T13:34:00Z" }))).toBe("2026-12-24T13:34:00Z");
    expect(updatedAt(
      session, chat("closed", { lastActivityAt: "2026-12-24T13:34:00Z" }),
      chat("archived", { lastActivityAt: "2026-12-24T13:34:00Z", archivedAt: "2026-12-24T14:00:00Z" }),
    )).toBe("2026-12-14T09:00:00Z");
  });
  it("preserves projections across unrelated publications and updates them for relevant cards", () => {
    const state = stateWith([
      makeCard("bot", { kind: "bot", botId: "x" }),
      makeCard("worker", { parent: { threadId: "parent", byItemId: "1" } }),
      makeCard("other"),
    ]);
    const rows = botRows(state);
    const workers = workerThreads(state, "parent");
    expect(botRows(state)).toBe(rows);
    expect(workerThreads(state, "parent")).toBe(workers);
    const cards = { ...state.cards, other: makeCard("other", { title: "changed" }) };
    publishCardRevision(state.cards, cards, new Set(["other"]));
    const next = { ...state, cards };
    expect(botRows(next)).toBe(rows);
    expect(workerThreads(next, "parent")).toBe(workers);
    const changed = { ...cards, bot: makeCard("bot", { kind: "bot", botId: "x", title: "new" }), worker: makeCard("worker", { parent: { threadId: "parent", byItemId: "1" }, title: "new worker" }) };
    publishCardRevision(cards, changed, new Set(["bot", "worker"]));
    const final = { ...state, cards: changed };
    expect(botRows(final)).not.toBe(rows);
    expect(botRows(final)[0]?.name).toBe("new");
    expect(workerThreads(final, "parent")).not.toBe(workers);
    expect(workerThreads(final, "parent")[0]?.title).toBe("new worker");
  });
  it("keeps each worker projection stable when local node arguments alternate", () => {
    const state = stateWith([makeCard("worker", { parent: { threadId: "parent", byItemId: "1" } })]);
    const first = workerThreads(state, "parent", "local");
    workerThreads(state, "parent", "other");
    expect(workerThreads(state, "parent", "local")).toBe(first);
  });
  it("does not enumerate cards in botRows for an unrelated direct replacement", () => {
    const first = stateWith([makeCard("earlier", { kind: "bot" }), makeCard("bot", { kind: "bot" }), makeCard("plain")]);
    botRows(first);
    let visits = 0;
    const next = new Proxy({ ...first.cards, plain: makeCard("plain", { title: "changed" }) }, {
      ownKeys(target) { visits++; return Reflect.ownKeys(target); },
    });
    publishCardRevision(first.cards, next, new Set(["plain"]));
    expect(botRows({ ...first, cards: next }).map((row) => row.botId)).toEqual(["main"]);
    expect(visits).toBe(0);
    const changedBot = new Proxy({ ...next, bot: makeCard("bot", { kind: "bot", title: "new" }) }, {
      ownKeys(target) { visits++; return Reflect.ownKeys(target); },
    });
    visits = 0;
    publishCardRevision(next, changedBot, new Set(["bot"]));
    expect(botRows({ ...first, cards: changedBot })[0]?.name).toBe("new");
    expect(visits).toBe(0);
  });
  it("matches a fresh scan across replacements, duplicates, missed revisions, resets and forks", () => {
    let state = stateWith([
      makeCard("a", { kind: "bot", botId: "x" }), makeCard("b", { kind: "bot", botId: "x" }),
      makeCard("c", { kind: "bot", botId: "y" }), makeCard("plain"),
    ]);
    state.bots = { profile: { botId: "profile", sessionThreadId: "plain", name: "Profile", purpose: "", role: "member", face: { shape: "circle", color: "#555", goat: false }, defaultModelSelection: { instanceId: "codex", model: "test" } } };
    const check = (s: HostState) => {
      const actual = botRows(s);
      expect(actual).toEqual(botRows({ ...s, cards: { ...s.cards } }));
      expect(botRows(s)).toBe(actual);
    };
    check(state);
    expect(botRows(state).map((r) => r.botId)).toEqual(["profile", "x", "y"]);
    expect(botRows(state)[1]?.card).toBe(state.cards.b);
    let seed = 71239;
    const keys = ["a", "b", "c", "plain"];
    for (let step = 0; step < 160; step++) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const previous = state.cards;
      const next = { ...previous };
      const changed = new Set<string>();
      for (let n = 0; n < 1 + (seed % 3); n++) {
        seed = (seed * 1664525 + 1013904223) >>> 0;
        const key = keys[seed % keys.length]!;
        next[key] = makeCard(key, { kind: (seed & 8) ? "bot" : "worker", botId: (seed & 16) ? "x" : "y", title: String(step), status: (seed & 32) ? "running" : "idle" });
        changed.add(key);
      }
      if (step % 11 !== 0) publishCardRevision(previous, next, step % 13 === 0 ? null : changed);
      if (step % 17 === 0) {
        const fork = { ...previous, plain: makeCard("plain", { title: "fork" }) };
        publishCardRevision(previous, fork, new Set(["plain"]));
        check({ ...state, cards: fork });
      }
      if (step % 19 === 0) {
        const skipped = { ...next, plain: makeCard("plain", { title: "skipped" }) };
        publishCardRevision(previous, next, changed);
        publishCardRevision(next, skipped, new Set(["plain"]));
        state = { ...state, cards: skipped };
      } else state = { ...state, cards: next };
      check(state);
    }
    state.cards.plain = makeCard("plain", { title: "in-place" });
    publishCardRevision(state.cards, state.cards, new Set(["plain"]));
    check(state);
  });


  it("uses current bot order and the last duplicate after deletion and reinsertion", () => {
    const original = stateWith([
      makeCard("a", { kind: "bot", botId: "x" }),
      makeCard("b", { kind: "bot", botId: "y" }),
      makeCard("c", { kind: "bot", botId: "x" }),
    ]);
    const before = botRows(original);
    const order = (rows: typeof before) => rows.map(row => [row.botId, row.card?.id]);
    expect(order(before)).toEqual([["x", "c"], ["y", "b"]]);

    const reinserted = { ...original.cards };
    delete reinserted.a;
    reinserted.a = makeCard("a", { kind: "bot", botId: "x" });
    publishCardRevision(original.cards, reinserted, null);
    const reordered = botRows({ ...original, cards: reinserted });
    expect(order(reordered)).toEqual([["y", "b"], ["x", "a"]]);

    const removed = { ...reinserted };
    delete removed.a;
    publishCardRevision(reinserted, removed, null);
    expect(order(botRows({ ...original, cards: removed }))).toEqual([["y", "b"], ["x", "c"]]);
    expect(order(before)).toEqual([["x", "c"], ["y", "b"]]);
    expect(order(reordered)).toEqual([["y", "b"], ["x", "a"]]);
  });

  it("does not retain old card maps after the last read while current rows stay live", async () => {
    setFlagsFromString("--expose_gc");
    const collect = runInNewContext("gc") as () => void;
    function setup() {
      let state = stateWith([makeCard("bot", { kind: "bot" }), makeCard("plain")]);
      const history: WeakRef<object>[] = [];
      for (let i = 0; i < 30; i++) {
        botRows(state);
        history.push(new WeakRef(state.cards));
        const cards = { ...state.cards, plain: makeCard("plain", { title: String(i) }) };
        publishCardRevision(state.cards, cards, new Set(["plain"]));
        state = { ...state, cards };
      }
      return { history, state, rows: botRows(state) };
    }
    const live = setup();
    for (let i = 0; i < 4; i++) { await new Promise<void>((resolve) => setTimeout(resolve, 0)); collect(); }
    expect(live.history.filter((ref) => ref.deref())).toHaveLength(0);
    expect(botRows(live.state)).toBe(live.rows);
    function closedConsumer() {
      const state = stateWith([makeCard("bot", { kind: "bot" }), makeCard("plain")]);
      return { map: new WeakRef(state.cards), rows: botRows(state) };
    }
    const closed = closedConsumer();
    for (let i = 0; i < 4; i++) { await new Promise<void>((resolve) => setTimeout(resolve, 0)); collect(); }
    expect(closed.map.deref()).toBeUndefined();
    expect(closed.rows).toHaveLength(1);
  });

  it("does not retain the previous bot or preferred session card through the current revision", async () => {
    setFlagsFromString("--expose_gc");
    const collect = runInNewContext("gc") as () => void;
    function setup() {
      const old = stateWith([makeCard("bot", { kind: "bot", botId: "x" }), makeCard("session")]);
      old.bots = { profile: { botId: "profile", sessionThreadId: "session", name: "Profile", purpose: "", role: "member", face: { shape: "circle", color: "#555", goat: false }, defaultModelSelection: { instanceId: "codex", model: "test" } } };
      botRows(old);
      const bot = new WeakRef(old.cards.bot!);
      const session = new WeakRef(old.cards.session!);
      const cards = { bot: makeCard("bot", { kind: "bot", botId: "x", title: "new" }), session: makeCard("session", { title: "new" }) };
      publishCardRevision(old.cards, cards, new Set(["bot", "session"]));
      const state = { ...old, cards };
      return { bot, session, state, rows: botRows(state) };
    }
    const live = setup();
    for (let i = 0; i < 4; i++) { await new Promise<void>((resolve) => setTimeout(resolve, 0)); collect(); }
    expect(live.bot.deref()).toBeUndefined();
    expect(live.session.deref()).toBeUndefined();
    expect(botRows(live.state)).toBe(live.rows);
  });
  it("includes both parent.threadId and launchedBy.threadId workers, deduplicates shared ownership, and excludes archived or self cards", () => {
    const botThreadId = "t-bot-main";
    const localSubagent = makeCard("t-sub", {
      parent: { threadId: botThreadId, byItemId: "item-1" },
      updatedAt: "2026-12-01T10:01:00Z",
    });
    const launchedWorker = makeCard("t-launched", {
      kind: "user",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
        via: "thread_launch",
      },
      updatedAt: "2026-12-01T10:02:00Z",
    });
    const remoteTaskCreate = makeCard("t-remote", {
      machine: { nodeId: "peer-1", name: "Studio Mac" },
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: "env-local",
        environmentLabel: "Laptop",
        threadTitle: "Main Bot",
        via: "delegate_task",
      },
      updatedAt: "2026-12-01T10:03:00Z",
    });
    const bothParentAndLauncher = makeCard("t-both", {
      parent: { threadId: botThreadId, byItemId: "item-2" },
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
      updatedAt: "2026-12-01T10:04:00Z",
    });
    const archivedLaunched = makeCard("t-archived", {
      archivedAt: "2026-12-01T10:05:00Z",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
    });
    const selfRef = makeCard(botThreadId, {
      kind: "bot",
      launchedBy: {
        kind: "launch",
        threadId: botThreadId,
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Main Bot",
      },
    });
    const unrelated = makeCard("t-other", {
      launchedBy: {
        kind: "launch",
        threadId: "t-other-bot",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Other Bot",
      },
    });

    const state = stateWith([
      localSubagent,
      launchedWorker,
      remoteTaskCreate,
      bothParentAndLauncher,
      archivedLaunched,
      selfRef,
      unrelated,
    ]);

    const workers = workerThreads(state, botThreadId);
    expect(workers.map((c) => c.id)).toEqual(["t-both", "t-remote", "t-launched", "t-sub"]);
    // WeakMap cache returns identical reference for repeated reads on unchanged cards.
    expect(workerThreads(state, botThreadId)).toBe(workers);
  });

  it("sorts flat Bot Home tasks by needs_you -> failed -> running -> done (newest first within each group)", () => {
    const botThreadId = "t-bot";
    const cards = [
      makeCard("done-old", { status: "idle", updatedAt: "2026-12-01T08:00:00Z", parent: { threadId: botThreadId, byItemId: "1" } }),
      makeCard("done-new", { status: "idle", updatedAt: "2026-12-01T12:00:00Z", parent: { threadId: botThreadId, byItemId: "2" } }),
      makeCard("run-old", { status: "running", updatedAt: "2026-12-01T09:00:00Z", parent: { threadId: botThreadId, byItemId: "3" } }),
      makeCard("queued-new", { status: "queued", updatedAt: "2026-12-01T11:30:00Z", parent: { threadId: botThreadId, byItemId: "4" } }),
      makeCard("prep-failed", {
        status: "queued",
        workspace: { preparation: "failed" } as unknown as NonNullable<ThreadCard["workspace"]>,
        updatedAt: "2026-12-01T11:00:00Z",
        launchedBy: { kind: "launch", threadId: botThreadId, environmentId: null, environmentLabel: null, threadTitle: null },
      }),
      makeCard("failed-new", { status: "failed", updatedAt: "2026-12-01T11:45:00Z", parent: { threadId: botThreadId, byItemId: "5" } }),
      makeCard("needs-old", { status: "needs_you", updatedAt: "2026-12-01T07:00:00Z", parent: { threadId: botThreadId, byItemId: "6" } }),
      makeCard("needs-new", {
        status: "needs_you",
        updatedAt: "2026-12-01T10:30:00Z",
        launchedBy: { kind: "launch", threadId: botThreadId, environmentId: null, environmentLabel: null, threadTitle: null },
      }),
    ];

    expect(botTaskBucket(cards[4]!)).toBe("failed");
    expect(botTaskBucket(cards[3]!)).toBe("running");

    const fromSelector = workerThreads(stateWith(cards), botThreadId);
    const expectedOrder = [
      "needs-new",
      "needs-old",
      "failed-new",
      "prep-failed",
      "queued-new",
      "run-old",
      "done-new",
      "done-old",
    ];
    expect(fromSelector.map((c) => c.id)).toEqual(expectedOrder);
    expect(sortBotTasks(cards).map((c) => c.id)).toEqual(expectedOrder);
    expect([...cards].sort(compareBotTasks).map((c) => c.id)).toEqual(expectedOrder);
  });
});

describe("workerThreads with this machine's node id", () => {
  it("never lists a worker another machine launched under this machine's same-id thread", () => {
    const peer = { nodeId: "peer", name: "Peer" };
    const bot = makeCard("shared", { kind: "bot" });
    // Launched by the thread "shared" on "studio", whose card this map does not hold.
    const foreign = makeCard("foreign", { machine: peer, launchedBy: { kind: "launch", threadId: "shared", environmentId: "studio", environmentLabel: null, threadTitle: null } } as Partial<ThreadCard>);
    const mine = makeCard("mine", { machine: peer, launchedBy: { kind: "launch", threadId: "shared", environmentId: "this-mac", environmentLabel: null, threadTitle: null } } as Partial<ThreadCard>);
    const state: HostState = { ...emptyState(), cards: { shared: bot, [threadKey("foreign", peer)]: foreign, [threadKey("mine", peer)]: mine } };
    expect(workerThreads(state, "shared", "this-mac").map((c) => c.id)).toEqual(["mine"]);
    expect(workerThreads(state, "shared", null).map((c) => c.id)).toEqual([]);
  });
});

it("keeps standalone sessions local and exact on cold and incremental reads", () => {
  const machine = { nodeId: "third", name: "Studio" };
  const local = makeCard("local", { kind: "bot", botId: "main" });
  const remote = makeCard("local", { kind: "bot", botId: "main", machine });
  const key = threadKey(remote.id, machine);
  const state = stateWith([local]);
  state.cards[key] = remote;
  expect(botRows(state)[0]?.card).toBe(local);
  const next = { ...state.cards, [key]: { ...remote, title: "updated" } };
  publishCardRevision(state.cards, next, new Set([key]));
  expect(botRows({ ...state, cards: next })[0]?.card).toBe(local);
  const bots = { main: { botId: "main", sessionThreadId: "missing", name: "Home", purpose: "", role: "main" as const, face: { shape: "circle", color: "zinc", goat: false }, defaultModelSelection: { instanceId: "codex", model: "test" } } };
  expect(botRows({ ...state, bots })[0]?.card).toBeNull();
  expect(botRows({ ...state, cards: { [key]: remote } })).toEqual([]);
});

it("hides old silent bot excerpts before Markdown formatting and keeps real prose and requests", () => {
  const bot = makeCard("b", { kind: "bot" });
  for (const latestAnswerExcerpt of ["NO_REPLY", "`NO_REPLY`", "**HEARTBEAT_OK**", "[SILENT] quiet"]) {
    expect(botPreviewLine({ ...bot, latestAnswerExcerpt })).toBe("");
    expect(botPreviewLine({ ...bot, latestAnswerExcerpt, needsYou: {kind: "question", summary: "Choose a file"} })).toBe("Choose a file");
  }
  expect(botPreviewLine({ ...bot, latestAnswerExcerpt: "NO_REPLY\n<USER_REQUEST>Check</USER_REQUEST>\nBuild passed" })).toBe("Build passed");
  expect(botPreviewLine({ ...bot, latestAnswerExcerpt: "Use `NO_REPLY` for silence" })).toBe("Use NO_REPLY for silence");
});
