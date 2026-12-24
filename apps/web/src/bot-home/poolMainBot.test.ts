// W2-Pool multi-desktop Bot home: a desktop whose Pool main bot lives on another machine shows that bot as its main row.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotProfile, HostFrame, ThreadCard } from "../host/wire.ts";
import { botRows, emptyState, type HostState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { BotChatTestTransport, connectedClient, makeBotCard } from "./botChatTestHarness.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import {
  POOL_MAIN_REFRESH_MS, POOL_MAIN_RETRY_MS, botCanSend, botSendTarget, createPoolMainReader,
  outboxBelongsToBot, poolDraftKey, poolMainReaderFor, poolMainRows, threadSendTarget, type PoolMain,
} from "./poolMainBot.ts";

const HOME = { nodeId: "m-home", name: "Home Mac" };
const OTHER = { nodeId: "m-other", name: "Studio" };

function profile(patch: Partial<BotProfile> = {}): BotProfile {
  return {
    botId: "goat",
    name: "GOAT",
    purpose: "Your main bot",
    face: { shape: "goat", color: "#0169CC", goat: false },
    role: "main",
    sessionThreadId: "thr-home-main",
    ...patch,
  } as BotProfile;
}

const remoteCard = (id: string, machine: { nodeId: string; name: string }, patch: Partial<ThreadCard> = {}) =>
  makeBotCard(id, { botId: "goat", machine, latestAnswerExcerpt: `answer on ${machine.name}`, ...patch });

/** A travel desktop in a Pool: its own former main archived (same id `goat`), the home main's session card and another
 * machine's `goat` card in its remote cards. */
function travelState(): HostState {
  const archived = profile({ name: "GOAT archive (travel)", role: "member", sessionThreadId: "thr-local", archivedAt: "2026-12-10T00:00:00Z" });
  const homeCard = remoteCard("thr-home-main", HOME, { status: "running" });
  const otherCard = remoteCard("thr-other-main", OTHER);
  return {
    ...emptyState(),
    bots: { goat: archived },
    cards: {
      "thr-local": makeBotCard("thr-local", { botId: "goat" }),
      [threadKey(homeCard.id, HOME)]: homeCard,
      [threadKey(otherCard.id, OTHER)]: otherCard,
    },
  };
}

const HOME_MAIN: PoolMain = { machine: { nodeId: HOME.nodeId, name: HOME.nodeId }, profile: profile() };

describe("poolMainRows", () => {
  it("uses plain session and needs-you lines without mutating either card", () => {
    const state = travelState();
    state.cards["thr-local"] = makeBotCard("thr-local", { botId: "goat", latestAnswerExcerpt: "**Ready** `goat_thread_send`" });
    const key = threadKey("thr-home-main", HOME);
    state.cards[key] = remoteCard("thr-home-main", HOME, { needsYou: { kind: "approval", summary: "Check [PR](url)" } });
    expect(botRows(state)[0]?.line).toBe("Ready goat_thread_send");
    expect(poolMainRows(state.cards, HOME_MAIN)[0]?.line).toBe("Check PR");
    expect(state.cards[key]?.needsYou?.summary).toBe("Check [PR](url)");
  });

  it("replaces even a live local main and retains each missing session as unavailable", () => {
    const dated = travelState();
    const tab = remoteCard("tab-open", HOME, { lastActivityAt: "2026-12-24T13:34:00Z" });
    dated.cards[threadKey(tab.id, HOME)] = tab;
    dated.cards[tab.id] = makeBotCard(tab.id, { botId: "goat", lastActivityAt: "2026-12-24T20:00:00Z" });
    const tabbed = { ...HOME_MAIN, profile: profile({ chatTabs: [{ threadId: "tab-open" }] }) };
    expect(poolMainRows(dated.cards, tabbed)[0]?.updatedAt, "the Hub's chat, never a local one with its id").toBe("2026-12-24T13:34:00Z");
    const state = travelState();
    state.bots.goat = profile({ sessionThreadId: "thr-local" });
    expect(botRows(state)[0]?.card?.id).toBe("thr-local");
    const pool = { ...HOME_MAIN, members: [ops] };
    const rows = poolMainRows(state.cards, pool);
    expect(poolMainRows(state.cards, pool)).toBe(rows);
    expect(rows).toMatchObject([
      { botId: "goat", role: "main", name: "GOAT", threadId: "thr-home-main", state: "working", line: "answer on Home Mac", card: { machine: HOME } },
      { botId: "ops", role: "member", card: null, threadId: null },
    ]);
    delete state.cards[threadKey("thr-home-main", HOME)];
    expect(poolMainRows(state.cards, HOME_MAIN)).toMatchObject([{ card: null, threadId: null, role: "main" }]);
  });

  it("requires machine, thread, kind and bot to match even under the right key", () => {
    const state = travelState();
    const key = threadKey("thr-home-main", HOME);
    for (const patch of [{ machine: OTHER }, { id: "wrong" }, { botId: "other" }, { kind: "worker" as const }, { archivedAt: "2026-12-12" }]) {
      state.cards = { ...state.cards, [key]: remoteCard("thr-home-main", HOME, patch) };
      expect(poolMainRows(state.cards, HOME_MAIN)[0]?.card).toBeNull();
    }
  });
});

function connected() {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  return { transport, client };
}

function statusSub(transport: BotChatTestTransport): string {
  const sub = transport.sent.find((f) => f.type === "subscribe_host_status");
  if (sub?.type !== "subscribe_host_status") throw new Error("no host_status subscription");
  return sub.subId;
}

function emitStatus(transport: BotChatTestTransport, fields: Record<string, unknown>) {
  transport.emit({ type: "host_status", subId: statusSub(transport), ...fields } as unknown as HostFrame);
}

function listBotsFrames(transport: BotChatTestTransport) {
  return transport.sent.filter((f) => f.type === "list_bots");
}

function answer(transport: BotChatTestTransport, index: number, value: { ok: true; bots: BotProfile[] } | { ok: false }) {
  const frame = listBotsFrames(transport)[index];
  if (frame?.type !== "list_bots") throw new Error("no list_bots");
  transport.emit((value.ok
    ? { type: "command_result", reqId: frame.reqId, ok: true, value: { bots: value.bots } }
    : { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: "offline", retryable: true } }) as unknown as HostFrame);
}

const settle = () => new Promise<void>((resolve) => queueMicrotask(resolve));

describe("createPoolMainReader", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it("refreshes Hub tabs on a peer profile change without invalidating the open chat", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    const stop = reader.subscribe(() => {});
    const status = { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } };
    emitStatus(transport, { ...status, remoteBotRevision: 0 });
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    const first = reader.get();
    emitStatus(transport, { ...status, remoteBotRevision: 1 });
    expect(reader.get()).toBe(first);
    expect(listBotsFrames(transport)).toHaveLength(2);
    answer(transport, 1, { ok: true, bots: [profile({ chatTabs: [{ threadId: "chat" }] })] });
    await settle();
    expect(reader.get()?.profile.chatTabs).toEqual([{ threadId: "chat" }]);
    expect(reader.get()?.key).toBe(first?.key);
    stop();
  });

  it("reads the Pool main's profile from its machine once host_status names it, and again after the refresh time", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    let changes = 0;
    const stop = reader.subscribe(() => { changes += 1; });

    emitStatus(transport, { remoteBots: true });
    expect(listBotsFrames(transport)).toHaveLength(0);

    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    expect(listBotsFrames(transport)).toHaveLength(1);
    expect(listBotsFrames(transport)[0]).toMatchObject({ machine: { nodeId: HOME.nodeId } });

    answer(transport, 0, { ok: true, bots: [ops, profile()] });
    await settle();
    expect(reader.get()).toMatchObject({ machine: { nodeId: HOME.nodeId, name: HOME.nodeId }, profile: profile(), members: [ops] });
    expect(changes).toBe(3);

    // No new read before the refresh time, also not on another status; then one more, and an equal answer changes nothing.
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS - 1);
    expect(listBotsFrames(transport)).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(listBotsFrames(transport)).toHaveLength(2);
    answer(transport, 1, { ok: true, bots: [ops, profile()] });
    await settle();
    expect(changes).toBe(3);

    // The main left this machine's view (it holds the main now, or the Pool is off): no main, no more reads.
    emitStatus(transport, { remoteBots: true });
    expect(reader.get()).toBeNull();
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS * 2);
    expect(listBotsFrames(transport)).toHaveLength(2);
    stop();
  });

  it("refresh() reads the Hub again at once (a change made there from here), and once more after a read in flight", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    reader.refresh();
    expect(listBotsFrames(transport)).toHaveLength(0);
    const stop = reader.subscribe(() => {});
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    expect(listBotsFrames(transport)).toHaveLength(1);
    // In flight: no second request now, one more right after the answer.
    reader.refresh();
    expect(listBotsFrames(transport)).toHaveLength(1);
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    expect(listBotsFrames(transport)).toHaveLength(2);
    const changed = profile({ defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } });
    answer(transport, 1, { ok: true, bots: [changed] });
    await settle();
    expect(reader.get()?.profile.defaultModelSelection).toEqual({ instanceId: "codex", model: "gpt-6.1-terra" });
    // Idle: refresh reads at once, well before the refresh time.
    reader.refresh();
    expect(listBotsFrames(transport)).toHaveLength(3);
    expect(listBotsFrames(transport)[2]).toMatchObject({ machine: { nodeId: HOME.nodeId } });
    stop();
    reader.refresh();
    expect(listBotsFrames(transport)).toHaveLength(3);
  });

  it("recovers from a failed read without another status, backing off, and stops with the last watcher", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    const stop = reader.subscribe(() => {});
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    answer(transport, 0, { ok: false });
    await settle();
    expect(reader.get()).toBeNull();

    vi.advanceTimersByTime(POOL_MAIN_RETRY_MS - 1);
    expect(listBotsFrames(transport)).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(listBotsFrames(transport)).toHaveLength(2);
    // That machine is up but its main bot is not listed yet: tried again after twice the wait.
    answer(transport, 1, { ok: true, bots: [] });
    await settle();
    vi.advanceTimersByTime(POOL_MAIN_RETRY_MS * 2 - 1);
    expect(listBotsFrames(transport)).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(listBotsFrames(transport)).toHaveLength(3);
    answer(transport, 2, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()?.profile.sessionThreadId).toBe("thr-home-main");

    stop();
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS * 2);
    expect(listBotsFrames(transport)).toHaveLength(3);
  });

  it("reads a status the feed replays from its cache, and reads again when watched again after the last watcher left", async () => {
    const { transport, client } = connected();
    // Another screen already watches host_status and has the Pool main: a new watcher gets it replayed synchronously.
    const other = client.watchHostStatus(() => {});
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    const reader = createPoolMainReader(client);
    const stop = reader.subscribe(() => {});
    expect(listBotsFrames(transport)).toHaveLength(1);
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()?.profile.sessionThreadId).toBe("thr-home-main");

    stop();
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS * 2);
    expect(listBotsFrames(transport)).toHaveLength(1);
    const again = reader.subscribe(() => {});
    expect(listBotsFrames(transport)).toHaveLength(2);
    answer(transport, 1, { ok: true, bots: [profile({ name: "GOAT 2" })] });
    await settle();
    expect(reader.get()?.profile.name).toBe("GOAT 2");
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS);
    expect(listBotsFrames(transport)).toHaveLength(3);
    again();
    other();
  });

  it("drops an answer for an earlier main and reads the new machine", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    const stop = reader.subscribe(() => {});
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: OTHER.nodeId } });
    expect(listBotsFrames(transport)).toHaveLength(2);
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()).toBeNull();
    answer(transport, 1, { ok: true, bots: [profile({ sessionThreadId: "thr-other-main" })] });
    await settle();
    expect(reader.get()?.machine.nodeId).toBe(OTHER.nodeId);
    expect(reader.get()?.profile.sessionThreadId).toBe("thr-other-main");
    stop();
  });

  it("never asks a host that cannot route list_bots to another machine, and skips an archived profile", async () => {
    const { transport, client } = connected();
    const reader = createPoolMainReader(client);
    const stop = reader.subscribe(() => {});
    emitStatus(transport, { poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS);
    expect(listBotsFrames(transport)).toHaveLength(0);
    emitStatus(transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } });
    answer(transport, 0, { ok: true, bots: [profile({ archivedAt: "2026-12-10T00:00:00Z" })] });
    await settle();
    expect(reader.get()).toBeNull();
    stop();
  });
});

it("drops a profile and its outstanding refresh when the same pool main loses remoteBots", async () => {
  vi.useFakeTimers();
  const { transport, client } = connected();
  const reader = createPoolMainReader(client);
  const stop = reader.subscribe(() => {});
  const poolMain = { botId: "goat", nodeId: HOME.nodeId };
  try {
    emitStatus(transport, { remoteBots: true, poolMain });
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()?.profile.name).toBe("GOAT");
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS);
    emitStatus(transport, { remoteBots: false, poolMain });
    expect(reader.get()).toBeNull();
    answer(transport, 1, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()).toBeNull();
    emitStatus(transport, { remoteBots: true, poolMain });
    expect(listBotsFrames(transport)).toHaveLength(3);
  } finally {
    stop();
    client.close();
    vi.useRealTimers();
  }
});

const owner = (nodeId: string, generation: string, rosterRevision = "1") => ({
  v: 1, clusterId: "cluster", nodeId, generation, rosterRevision, phase: "ready",
  roster: { "origin/goat": "goat", "origin/ops": "ops" },
});
const ops = profile({ botId: "ops", name: "Hub Ops", role: "member", sessionThreadId: "ops-chat" });
const hubProfiles = [ops, profile(), profile({ botId: "private", role: "member", sessionThreadId: "private-chat" })];

it("invalidates A → B → A and revision reads, including revoked or unrecognized status", async () => {
  const { transport, client } = connected();
  const reader = createPoolMainReader(client);
  const stop = reader.subscribe(() => {});
  try {
    const publish = (poolOwner: { nodeId: string }) => emitStatus(transport, { remoteBots: true, poolOwner, poolMain: { nodeId: poolOwner.nodeId, botId: "goat" } });
    publish(owner(HOME.nodeId, "1"));
    publish(owner(OTHER.nodeId, "2"));
    publish(owner(HOME.nodeId, "3"));
    expect(listBotsFrames(transport).map((f) => f.machine?.nodeId)).toEqual([HOME.nodeId, OTHER.nodeId, HOME.nodeId]);
    answer(transport, 2, { ok: true, bots: hubProfiles });
    answer(transport, 1, { ok: true, bots: [profile({ name: "old B" })] });
    answer(transport, 0, { ok: true, bots: [profile({ name: "old A" })] });
    await settle();
    expect(reader.get()?.profile.name).toBe("GOAT");
    expect(reader.get()?.members).toEqual([ops]);
    publish(owner(HOME.nodeId, "3", "2"));
    expect(reader.get()).toBeNull();
    expect(listBotsFrames(transport)).toHaveLength(4);
    for (const patch of [{ phase: "preparing" }, { phase: "unavailable" }, { phase: "unknown" }, { v: 2 }, { rosterRevision: 2 }]) {
      publish({ ...owner(HOME.nodeId, "3"), ...patch });
      expect(reader.snapshot()).toBe("waiting");
    }
    answer(transport, 3, { ok: true, bots: hubProfiles });
    await settle();
    expect(reader.snapshot()).toBe("waiting");
    expect(listBotsFrames(transport)).toHaveLength(4);
  } finally { stop(); client.close(); }
});

it("on the Hub reads local list_bots and maps a renamed main while excluding unrelated profiles", async () => {
  const { transport, client } = connected();
  const reader = createPoolMainReader(client);
  const stop = reader.subscribe(() => {});
  try {
    const poolOwner = { ...owner(HOME.nodeId, "9007199254740993"), roster: { "origin/goat": "imported", "origin/ops": "ops" } };
    emitStatus(transport, { poolOwner });
    expect(listBotsFrames(transport)).toHaveLength(1);
    expect(listBotsFrames(transport)[0]).not.toHaveProperty("machine");
    const imported = profile({ botId: "imported", sessionThreadId: "local-hub" });
    answer(transport, 0, { ok: true, bots: [...hubProfiles, imported] });
    await settle();
    const rows = poolMainRows({ "local-hub": makeBotCard("local-hub", { botId: "imported" }) }, reader.get()!);
    expect(rows).toMatchObject([
      { role: "main", botId: "imported", logicalId: "origin/goat", threadId: "local-hub", expectedPoolOwner: { generation: "9007199254740993" } },
      { role: "member", botId: "ops", logicalId: "origin/ops", threadId: null },
    ]);
    emitStatus(transport, { remoteBots: true, poolOwner, poolMain: { nodeId: OTHER.nodeId, botId: "imported" } });
    expect(reader.snapshot()).toBe("waiting");
  } finally { stop(); client.close(); }
});

it("revokes the entire roster on permission loss and does not restore it from a dropped connection", async () => {
  vi.useFakeTimers();
  const { transport, client } = connected();
  const reader = createPoolMainReader(client);
  const stop = reader.subscribe(() => {});
  try {
    emitStatus(transport, { remoteBots: true, poolOwner: owner(HOME.nodeId, "1"), poolMain: { nodeId: HOME.nodeId, botId: "goat" } });
    answer(transport, 0, { ok: true, bots: hubProfiles });
    await settle();
    expect(reader.get()?.members).toEqual([ops]);
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS);
    const frame = listBotsFrames(transport)[1]!;
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "permission_denied", reason: "not_allowed", message: "Permission denied", retryable: false } } as unknown as HostFrame);
    await settle();
    expect(reader.snapshot()).toBe("waiting");
    transport.setState("closed");
    expect(reader.snapshot()).toBe("waiting");
    vi.advanceTimersByTime(POOL_MAIN_REFRESH_MS);
    expect(listBotsFrames(transport)).toHaveLength(2);
  } finally { stop(); client.close(); vi.useRealTimers(); }
});

it("rebinds a quiet A card only after the new A roster resolves, without reviving the old send or draft", async () => {
  const card = remoteCard("thr-home-main", HOME);
  const { transport, client } = connectedClient(card);
  const reader = poolMainReaderFor(client);
  const stop = reader.subscribe(() => {});
  const key = threadKey(card.id, HOME);
  const cards = () => client.getSnapshot().state.cards;
  const publish = (nodeId: string, generation: string) =>
    emitStatus(transport, { remoteBots: true, poolMain: { nodeId, botId: "goat" }, poolOwner: owner(nodeId, generation) });
  try {
    publish(HOME.nodeId, "1");
    answer(transport, 0, { ok: true, bots: hubProfiles });
    await settle();
    const original = poolMainRows(cards(), reader.get()!)[0]!;
    expect(original.card).toBe(card);
    expect(botCanSend(client, original)).toBe(true);

    publish(OTHER.nodeId, "2");
    publish(HOME.nodeId, "3");
    answer(transport, 1, { ok: true, bots: hubProfiles });
    await settle();
    expect(reader.snapshot()).toBe("waiting");
    expect(botCanSend(client, original)).toBe(false);
    const sub = transport.sent.find((frame) => frame.type === "subscribe_cards")!;
    transport.emit({ type: "card_changed", subId: sub.subId, card: { ...card } });
    expect(cards()[key]).toBe(card);

    answer(transport, 2, { ok: true, bots: hubProfiles });
    await settle();
    const pool = reader.get()!;
    expect(pool.fence).toEqual({ clusterId: "cluster", nodeId: HOME.nodeId, generation: "3", rosterRevision: "1" });
    const rows = poolMainRows(cards(), pool);
    const current = rows[0]!;
    const missing = rows[1]!;
    expect(missing).toMatchObject({ botId: "ops", card: null, threadId: null });
    expect(botCanSend(client, missing)).toBe(false);
    expect(current.card).toBe(card);
    expect(botCanSend(client, current)).toBe(true);
    expect(botCanSend(client, original)).toBe(false);
    expect(botSendTarget(current)).toEqual({ botId: "goat", threadId: card.id, machine: HOME, expectedPoolOwner: pool.fence });
    expect(outboxBelongsToBot(botSendTarget(original), current)).toBe(false);
    expect(poolDraftKey(current)).not.toBe(poolDraftKey(original));

    const fresh = { ...card, cardSeq: 4 };
    expect(poolMainRows({ ...cards(), [key]: fresh }, pool)[0]?.card).toBe(fresh);
    publish(HOME.nodeId, "4");
    answer(transport, 3, { ok: true, bots: [profile({ sessionThreadId: "replacement" })] });
    await settle();
    const changed = poolMainRows(cards(), reader.get()!)[0]!;
    expect(changed).toMatchObject({ botId: "goat", card: null, threadId: null });
    expect(botCanSend(client, changed)).toBe(false);
    expect(botCanSend(client, current)).toBe(false);
  } finally { stop(); client.close(); }
});

it("rereads a local Hub on a profile-only edit and coalesces edits during a read", async () => {
  const { transport, client } = connectedClient(makeBotCard("thr-home-main", { botId: "goat" }));
  const reader = poolMainReaderFor(client);
  const stop = reader.subscribe(() => {});
  try {
    emitStatus(transport, { poolOwner: owner(HOME.nodeId, "1") });
    answer(transport, 0, { ok: true, bots: hubProfiles });
    await settle();
    const subId = client.getSnapshot().state.cardsSubId!;
    const edit = profile({ name: "Review", purpose: "Check builds",
      face: { ...profile().face, imageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png" } });
    transport.emit({ type: "bot_changed", subId, bot: edit });
    await vi.waitFor(() => expect(listBotsFrames(transport)).toHaveLength(2));
    const latest = { ...edit, name: "Release review" };
    transport.emit({ type: "bot_changed", subId, bot: latest });
    await vi.waitFor(() => expect(client.getSnapshot().state.bots.goat?.name).toBe(latest.name));
    answer(transport, 1, { ok: true, bots: [edit] });
    await vi.waitFor(() => expect(listBotsFrames(transport)).toHaveLength(3));
    answer(transport, 2, { ok: true, bots: [latest] });
    await settle();
    expect(poolMainRows(client.getSnapshot().state.cards, reader.get()!)[0]).toMatchObject({
      name: latest.name, purpose: latest.purpose, face: latest.face,
    });
  } finally { stop(); client.close(); }
});

it("retains the avatar machine on a remote roster row with no session card", () => {
  expect(poolMainRows({}, HOME_MAIN)[0]).toMatchObject({ avatarMachineId: HOME.nodeId, card: null });
});

it("#6208: a thread view's send target carries the Hub fence only for a conversation the verified roster holds", async () => {
  const card = remoteCard("thr-home-main", HOME);
  const { transport, client } = connectedClient(card);
  const reader = poolMainReaderFor(client);
  const stop = reader.subscribe(() => {});
  try {
    // While the roster is read, the bot id rides along so the client's Hub gate decides.
    expect(threadSendTarget(client, card)).toEqual({ threadId: card.id, machine: HOME, botId: "goat" });
    const withTab = profile({ chatTabs: [{ threadId: "tab-open" }, { threadId: "tab-closed", closedAt: "2026-12-16T00:00:00Z" }] });
    emitStatus(transport, { remoteBots: true, poolMain: { nodeId: HOME.nodeId, botId: "goat" }, poolOwner: owner(HOME.nodeId, "2") });
    answer(transport, 0, { ok: true, bots: [withTab, ops] });
    await settle();
    const fence = { clusterId: "cluster", nodeId: HOME.nodeId, generation: "2", rosterRevision: "1" };
    const at = (id: string, patch: Partial<ThreadCard> = {}) => remoteCard(id, HOME, patch);
    expect(threadSendTarget(client, card)).toEqual({ threadId: card.id, machine: HOME, botId: "goat", expectedPoolOwner: fence });
    // Chat tabs, open or closed, are the bot's chats as the host counts them (BotProfile::owns_chat).
    expect(threadSendTarget(client, at("tab-open"))?.expectedPoolOwner).toEqual(fence);
    expect(threadSendTarget(client, at("tab-closed"))?.expectedPoolOwner).toEqual(fence);
    expect(threadSendTarget(client, at("ops-chat", { botId: "ops" }))).toEqual({ threadId: "ops-chat", machine: HOME, botId: "ops", expectedPoolOwner: fence });
    // Another machine's copy, a session the bot does not own, or a bot outside the roster: nothing goes out.
    expect(threadSendTarget(client, remoteCard("thr-home-main", OTHER))).toBeNull();
    expect(threadSendTarget(client, at("someone-else"))).toBeNull();
    expect(threadSendTarget(client, at("private-chat", { botId: "private" }))).toBeNull();
    // Ordinary threads never take a fence.
    const worker = at("w-1", { kind: "worker", botId: "goat" });
    expect(threadSendTarget(client, worker)).toEqual({ threadId: "w-1", machine: HOME });
  } finally { stop(); client.close(); }
});

it("#6208: without a Hub, or on a Pool route with no owner, a bot conversation's target is unchanged", async () => {
  const card = remoteCard("thr-home-main", HOME);
  const { transport, client } = connectedClient(card);
  const reader = poolMainReaderFor(client);
  const stop = reader.subscribe(() => {});
  try {
    emitStatus(transport, {});
    expect(reader.snapshot()).toBeNull();
    expect(threadSendTarget(client, card)).toEqual({ threadId: card.id, machine: HOME });
    emitStatus(transport, { remoteBots: true, poolMain: { nodeId: HOME.nodeId, botId: "goat" } });
    answer(transport, 0, { ok: true, bots: [profile()] });
    await settle();
    expect(reader.get()?.fence).toBeUndefined();
    expect(threadSendTarget(client, card)).toEqual({ threadId: card.id, machine: HOME });
  } finally { stop(); client.close(); }
});
