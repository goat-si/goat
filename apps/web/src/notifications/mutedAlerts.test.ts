// @vitest-environment jsdom
// A source that alerts ten times in a minute, and what its mute may and may not silence.
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AttentionBatch, AttentionWatcher } from "@goat2/client";
import { blankCard } from "../host/fakeHost.ts";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { v1Notifications } from "../notifications.ts";
import { alertBursts, botAlertSource, mutedAlertStore, threadAlertSource } from "./alertBurst.ts";
import { startThreadNotifications, type NotificationEnv } from "./coordinator.ts";

const T0 = Date.parse("2026-12-24T00:00:00.000Z");
let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, new Date(T0).toISOString(), { botId: null, parent: null, model: "m", cwd: "~" }), status: "idle", appliedSeq: ++written, ...patch,
});
const scout = { botId: "scout", name: "Scout", sessionThreadId: "scout-thread" } as BotProfile;
const worker = (id: string, patch: Partial<ThreadCard> = {}) => card(id, { kind: "worker", parent: { threadId: "scout-thread" } as ThreadCard["parent"], ...patch });
const asks = (summary: string, n = 1): Partial<ThreadCard> => ({ status: "needs_you", openAsks: n, needsYou: { kind: "approval", summary } as ThreadCard["needsYou"], needsYouAt: new Date(T0 + n).toISOString() });
const finished = (minute: number): Partial<ThreadCard> => ({ status: "idle", latestRunCompletedAt: new Date(T0 + minute * 1000).toISOString(), latestRunOutcome: "completed" });

/** `desktop` closes banners by their tag, as the desktop shell does by its notification id. */
function start(opts: { mode?: string; permission?: ReturnType<NotificationEnv["permission"]>; bots?: Record<string, BotProfile>; screen?: { focused?: boolean; inbox?: boolean; refuses?: boolean } } = {}) {
  const screen = opts.screen ?? {};
  let attention: AttentionWatcher | undefined;
  let now = T0;
  const listeners = new Set<() => void>();
  let snapshot = { connection: "open", fromCache: false, state: { cards: {} as Record<string, ThreadCard>, bots: opts.bots ?? { scout }, cardsCaughtUp: true } };
  const up = new Map<string, { title: string; silent?: boolean | undefined; threadId?: string | undefined }>();
  const shown: string[] = [];
  const sounds: string[] = [];
  const stop = startThreadNotifications({
    kit: { ...v1Notifications, mode: () => (opts.mode ?? "notifications-and-sound") as never, playSound: ((kind: string) => { sounds.push(kind); }) as never },
    source: { getSnapshot: () => snapshot, subscribe: (l) => { listeners.add(l); return () => listeners.delete(l); }, watchAttention: (watcher) => { attention = watcher; return () => {}; } },
    env: {
      now: () => now, focused: () => screen.focused === true, windows: () => false, permission: () => opts.permission ?? "granted",
      show: (title, options) => { if (screen.refuses) return null; up.set(options.tag, { title, silent: options.silent, threadId: options.threadId }); shown.push(title); return { close: () => up.delete(options.tag) }; },
      reveal: () => {}, onFocus: () => () => {},
    },
    threadAlerts: () => "needs_you_and_results", botAlerts: () => "needs_you_and_results",
    soundPresets: () => ({ completed: "default", needsInput: "default" }) as never,
    openThreadIds: () => [], inboxFocused: () => screen.inbox === true, open: () => {}, announce: () => {},
  });
  const push = (cards: Record<string, ThreadCard>) => {
    now += 1_000;
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: { ...snapshot.state.cards, ...cards } } };
    for (const l of listeners) l();
  };
  return { push, screen, attention: () => attention!, up, shown, sounds, stop, now: () => now };
}
const banners = (h: ReturnType<typeof start>) => [...h.up.values()].map((b) => b.threadId).sort();

beforeEach(() => {
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage", { key: null }));
  alertBursts.dismiss(-1e15);
});

/** The first look only learns what is there; each further push is news. */
const primed = (h: ReturnType<typeof start>, ids: string[]) => h.push({ "scout-thread": card("scout-thread", { kind: "bot", botId: "scout", title: "Scout" }), ...Object.fromEntries(ids.map((id) => [id, worker(id)])) });

describe("alert bursts in the coordinator", () => {
  it("counts a bot and its workers together and offers the mute at the tenth alert", async () => {
    const h = start();
    const ids = Array.from({ length: 10 }, (_, i) => "w" + i);
    primed(h, ids);
    for (const id of ids.slice(0, 9)) h.push({ [id]: worker(id, asks("Run it?")) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(9));
    expect(alertBursts.get()).toBeNull();
    h.push({ w9: worker("w9", asks("Run it?")) });
    await vi.waitFor(() => expect(alertBursts.get()?.source.name).toBe("Scout"));
    h.stop();
  });
});

describe("a muted source", () => {
  const muteScout = async (h: ReturnType<typeof start>) => {
    h.push({ w0: worker("w0", asks("First?")) });
    await vi.waitFor(() => expect(h.shown.length + h.sounds.length).toBeGreaterThan(0));
    alertBursts.mute(botAlertSource("scout", "Scout"), h.now());
    h.up.clear(); h.shown.length = 0; h.sounds.length = 0;
  };

  it("is quiet about results, and still shows every waiting thread without a sound", async () => {
    const h = start();
    primed(h, ["w0", "a", "b", "c"]);
    await muteScout(h);
    h.push({ c: worker("c", finished(5)) });
    h.push({ a: worker("a", asks("Deploy A?")) });
    h.push({ b: worker("b", asks("Deploy B?")) });
    await vi.waitFor(() => expect(banners(h)).toEqual(["a", "b"]));
    expect(h.sounds).toEqual([]);
    // Answering one leaves the other's banner up.
    h.push({ b: worker("b", finished(9)) });
    await vi.waitFor(() => expect(banners(h)).toEqual(["a"]));
    h.stop();
  });

  it("keeps the newest request of a thread up where banners close by id", async () => {
    const h = start();
    primed(h, ["w0", "a"]);
    await muteScout(h);
    h.push({ a: worker("a", asks("First step?", 1)) });
    await vi.waitFor(() => expect(banners(h)).toEqual(["a"]));
    h.push({ a: worker("a", { ...asks("Second step?", 2) }) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(2));
    expect(banners(h)).toEqual(["a"]);
    h.stop();
  });

  it.each([["sound", "granted"], ["notifications-and-sound", "denied"]] as const)("keeps a request's sound when no banner can show (%s, permission %s)", async (mode, permission) => {
    const h = start({ mode, permission, bots: {} });
    h.push({ t: card("t"), other: card("other") });
    h.push({ t: card("t", asks("One?")) });
    await vi.waitFor(() => expect(h.sounds).toHaveLength(1));
    alertBursts.mute(threadAlertSource("t", "Thread t"), h.now());
    h.push({ t: card("t", asks("Two?", 2)) });
    await vi.waitFor(() => expect(h.sounds).toHaveLength(2));
    h.push({ t: card("t", finished(30)) });
    h.push({ other: card("other", asks("Another thread")) });
    await vi.waitFor(() => expect(h.sounds).toHaveLength(3));
    h.stop();
  });

  it("speaks up again after an hour", async () => {
    const h = start();
    primed(h, ["w0", "c"]);
    await muteScout(h);
    const [key] = Object.keys(mutedAlertStore.get());
    mutedAlertStore.update((muted) => ({ ...muted, [key!]: { name: "Scout", until: h.now() } }));
    h.push({ c: worker("c", finished(5)) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(1));
    h.stop();
  });

  it("keeps a thread's newest request up where a banner closes by its tag, muted or not", async () => {
    const h = start({ bots: {} });
    h.push({ t: card("t") });
    h.push({ t: card("t", asks("One?")) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(1));
    h.push({ t: card("t", asks("Two?", 2)) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(2));
    expect(banners(h)).toEqual(["t"]);
    alertBursts.mute(threadAlertSource("t", "Thread t"), h.now());
    const heard = h.sounds.length;
    h.push({ t: card("t", asks("Three?", 3)) });
    await vi.waitFor(() => expect(h.shown).toHaveLength(3));
    expect(banners(h)).toEqual(["t"]);
    expect(h.sounds).toHaveLength(heard);
    h.stop();
  });

  it.each([
    ["the window is in front on another thread", { focused: true }, {}],
    ["the Inbox is open", { focused: true, inbox: true }, { scout }],
    ["the system refuses the banner", { refuses: true }, { scout }],
  ] as const)("keeps a request's sound when %s", async (_, screen, bots) => {
    const h = start({ bots: { ...bots } });
    const make = "scout" in bots ? worker : card;
    h.push({ "scout-thread": card("scout-thread", { kind: "bot", botId: "scout", title: "Scout" }), t: make("t") });
    alertBursts.mute("scout" in bots ? botAlertSource("scout", "Scout") : threadAlertSource("t", "Thread t"), h.now());
    h.push({ t: make("t", asks("One?")) });
    await vi.waitFor(() => expect(banners(h)).toEqual(["t"]));
    expect(h.sounds).toEqual([]);
    Object.assign(h.screen, screen);
    h.push({ t: make("t", asks("Two?", 2)) });
    await vi.waitFor(() => expect(h.sounds).toEqual(["input"]));
    h.stop();
  });
});

describe("the host's attention feed", () => {
  const batch = (n: number, kind = "approval"): AttentionBatch => ({
    replay: false, gap: null, caughtUp: true,
    events: Array.from({ length: n }, (_, i) => ({ eventId: "e" + kind + i, threadId: "w" + i, botId: "scout", botName: "Scout", kind, occurredAt: new Date(T0).toISOString() })),
  }) as unknown as AttentionBatch;

  it("counts one sound for ten requests as one alert, and ten banners as ten", async () => {
    const silent = start({ permission: "denied" });
    silent.attention().events(batch(10));
    await vi.waitFor(() => expect(silent.sounds).toEqual(["input"]));
    expect(alertBursts.get()).toBeNull();
    silent.stop();
    const loud = start();
    loud.attention().events(batch(10));
    await vi.waitFor(() => expect(loud.up.size).toBe(10));
    expect(alertBursts.get()?.source.name).toBe("Scout");
    loud.stop();
  });

  it("drops a muted bot's results, and shows each waiting request without a sound", async () => {
    const h = start();
    alertBursts.mute(botAlertSource("scout", "Scout"), h.now());
    h.attention().events(batch(1, "finished"));
    h.attention().events(batch(2));
    await vi.waitFor(() => expect(banners(h)).toEqual(["w0", "w1"]));
    expect(h.shown).toHaveLength(2);
    expect(h.sounds).toEqual([]);
    h.stop();
  });
});
