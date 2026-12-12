// P5-N: GOAT 2's thread notifications (apps/web/src/notifications) driving the lifted v1 gate and announcer. Lives in the
// seam so it can use the real lifted pieces (v1Notifications) next to GOAT 2's coordinator.
import { describe, expect, it, vi } from "vitest";
import { blankCard } from "./host/fakeHost.ts";
import type { BotProfile, ThreadCard } from "./host/wire.ts";
import { startThreadNotifications, type NotificationEnv } from "./notifications/coordinator.ts";
import { cardSnoozed, notificationRoute, type BotAlerts, type ThreadAlerts } from "./notifications/cards.ts";
import { threadKey } from "./host/threadIdentity.ts";
import {
  NotificationPrefs,
  type NotificationSoundPreset,
  type NotificationSoundPresets,
} from "./notifications/prefs.ts";
import {
  SOUND_PRESET_PROFILES,
  __resetSoundPresetAudioForTests,
  playPresetNotificationSound,
  type AudibleNotificationSoundPreset,
} from "./notifications/soundPresets.ts";
import { openThreadPatch, threadsOnScreen } from "./notifications/ThreadNotifications.tsx";
import { setActiveInboxThreadId } from "./inbox/inboxSelection.ts";
import { DEFAULT_UI } from "./ui-state/uiState.ts";
import { v1Notifications } from "./notifications.ts";

const T0 = "2026-11-29T00:00:00.000Z";
const at = (minutes: number) => new Date(Date.parse(T0) + minutes * 60_000).toISOString();
// Each card sent is a new write as the host makes one (a goat.jsonl line): appliedSeq moves, so the coordinator sees it
// as changed; a test that needs "the same card again" pushes the very same object.
let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, T0, { botId: null, parent: null, model: "m", cwd: "~" }),
  status: "idle",
  appliedSeq: ++written,
  ...patch,
});
const ask = (kind: string, summary: string, n = 1): Partial<ThreadCard> => ({
  status: "needs_you",
  openAsks: n,
  needsYou: { kind, summary } as ThreadCard["needsYou"],
});

it("routes a remote child through its remote parent when ids collide", () => {
  const machine = { nodeId: "remote", name: "Remote" };
  const local = card("parent", { kind: "user" });
  const remote = card("parent", { kind: "bot", botId: "remote-bot", title: "Remote bot", machine });
  const child = card("child", { kind: "worker", machine, parent: { threadId: "parent" } as ThreadCard["parent"] });
  const localBots = { "remote-bot": { botId: "remote-bot", name: "Local bot", sessionThreadId: "parent" } as BotProfile };
  expect(notificationRoute(child, { parent: local, [threadKey(remote.id, machine)]: remote }, localBots))
    .toEqual({ kind: "bot", botId: "remote-bot", botName: "Remote bot", own: false });
});

function harness(opts: {
  mode?: string;
  threadAlerts?: ThreadAlerts;
  botAlerts?: BotAlerts;
  bots?: Record<string, BotProfile>;
  soundPresets?: NotificationSoundPresets;
  /** Drive the coordinator through HostClient.watchCards: the first wake looks at every card, later ones name the cards. */
  watchCards?: boolean;
} = {}) {
  const listeners = new Set<() => void>();
  const watchers = new Set<(changes: { all: boolean; ids: ReadonlySet<string> }) => void>();
  let looked = false;
  let snapshot = {
    connection: "open",
    fromCache: false,
    state: { cards: {} as Record<string, ThreadCard>, bots: opts.bots ?? {}, cardsCaughtUp: true },
  };
  const shown: Array<{ title: string; body?: string; tag: string; silent?: boolean; requireInteraction?: boolean; click: () => void; closed: boolean; closes: number }> = [];
  const sounds: string[] = [];
  const soundChecks: Array<{ kind: string; shouldPlay: () => boolean }> = [];
  const opened: string[] = [];
  const spoken: string[] = [];
  let reveals = 0;
  const focusListeners = new Set<() => void>();
  const modeListeners = new Set<() => void>();
  const page = {
    focused: false,
    windows: false,
    inboxFocused: false,
    open: [] as string[],
    permission: "granted" as ReturnType<NotificationEnv["permission"]>,
    mode: opts.mode ?? "notifications-and-sound",
  };
  const prefs = {
    threadAlerts: opts.threadAlerts ?? "needs_you",
    botAlerts: opts.botAlerts ?? "needs_you",
    soundPresets: opts.soundPresets ?? { completed: "chime" as NotificationSoundPreset, needsInput: "bell" as NotificationSoundPreset },
  };
  const env: NotificationEnv = {
    now: () => Date.parse(at(60)),
    focused: () => page.focused,
    windows: () => page.windows,
    permission: () => page.permission,
    show: (title, options, onClick) => {
      const entry = { title, ...options, click: onClick, closed: false, closes: 0 };
      shown.push(entry);
      return { close: () => { entry.closed = true; entry.closes += 1; } };
    },
    reveal: () => { reveals += 1; },
    onFocus: (listener) => { focusListeners.add(listener); return () => focusListeners.delete(listener); },
  };
  const stop = startThreadNotifications({
    kit: {
      ...v1Notifications,
      mode: () => page.mode as ReturnType<typeof v1Notifications.mode>,
      subscribe: (listener) => { modeListeners.add(listener); return () => modeListeners.delete(listener); },
      playSound: async (kind, shouldPlay) => {
        sounds.push(kind);
        soundChecks.push({ kind, shouldPlay });
      },
    },
    source: {
      getSnapshot: () => snapshot,
      subscribe: (l) => { listeners.add(l); return () => listeners.delete(l); },
      ...(opts.watchCards ? { watchCards: (cb: (changes: { all: boolean; ids: ReadonlySet<string> }) => void) => { watchers.add(cb); return () => { watchers.delete(cb); }; } } : {}),
    },
    env,
    threadAlerts: () => prefs.threadAlerts as ThreadAlerts,
    botAlerts: () => prefs.botAlerts as BotAlerts,
    soundPresets: () => prefs.soundPresets,
    openThreadIds: () => page.open,
    inboxFocused: () => page.inboxFocused,
    open: (id) => opened.push(id),
    announce: (text) => spoken.push(text),
  });
  // Card ids each wake names (null: everything, as a connection, catch-up or bots change wakes HostClient's watchers).
  const wake = (ids: string[] | null) => {
    for (const l of listeners) l();
    const changes = !looked || ids === null ? { all: true, ids: new Set<string>() } : { all: false, ids: new Set(ids) };
    looked = true;
    for (const w of watchers) w(changes);
  };
  const push = (...cards: ThreadCard[]) => {
    const next = { ...snapshot.state.cards };
    for (const c of cards) next[threadKey(c.id, c.machine)] = c;
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
    wake(cards.map((c) => threadKey(c.id, c.machine)));
  };
  /** Cards that arrive in a wake naming no cards (a reset or a machine's replay looks at everything). */
  const pushAll = (...cards: ThreadCard[]) => {
    const next = { ...snapshot.state.cards };
    for (const c of cards) next[threadKey(c.id, c.machine)] = c;
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
    wake(null);
  };
  const connection = (state: "open" | "closed") => {
    snapshot = { ...snapshot, connection: state, state: { ...snapshot.state, cardsCaughtUp: state === "open" } };
    wake(null);
  };
  const setBots = (bots: Record<string, BotProfile>) => {
    snapshot = { ...snapshot, state: { ...snapshot.state, bots } };
    wake(null);
  };
  const remove = (id: string) => {
    const { [id]: _gone, ...rest } = snapshot.state.cards;
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: rest } };
    wake([id]);
  };
  const resetting = (on: boolean) => {
    snapshot = { ...snapshot, state: { ...snapshot.state, cardsCaughtUp: !on } };
    wake(null);
  };
  const setMode = (mode: ReturnType<typeof v1Notifications.mode>) => {
    page.mode = mode;
    for (const l of modeListeners) l();
  };
  const focus = () => { page.focused = true; for (const l of focusListeners) l(); };
  return { push, pushAll, connection, resetting, setBots, remove, setMode, focus, page, prefs, shown, sounds, soundChecks, opened, spoken, get reveals() { return reveals; }, stop };
}

describe("thread notifications (P5-N)", () => {
  it("first sightings stay silent; a newly opened approval notifies once with its summary", () => {
    const h = harness();
    h.push(card("a"), card("b", ask("approval", "Run tests")));
    expect(h.shown).toHaveLength(0);
    h.push(card("a", ask("approval", "Delete build/")));
    expect(h.shown.map((n) => [n.title, n.body, n.silent])).toEqual([["Approval needed", "Delete build/ · Thread a", true]]);
    expect(h.sounds).toEqual(["input"]);
    // The same open ask on a later card change (title, time) does not notify again.
    h.push(card("a", { ...ask("approval", "Delete build/"), title: "Renamed", updatedAt: at(2) }));
    expect(h.shown).toHaveLength(1);
  });

  it("each newly opened ask notifies; one closing never does, also when the other kind is left", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it", 1)));
    h.push(card("a", ask("approval", "Run it", 2)));
    h.push(card("a", ask("question", "Which branch?", 1)));
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed", "Approval needed"]);
    h.push(card("a", ask("question", "Which branch?", 2)));
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed", "Approval needed", "Input needed"]);
  });

  it("an ask that replaces another at the same count notifies, also across a reconnect (review r1 P1)", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("question", "Which branch?")));
    h.connection("closed");
    h.push(card("a", ask("approval", "Push to main?")));
    h.connection("open");
    expect(h.shown.map((n) => [n.title, n.body])).toEqual([["Input needed", "Which branch? · Thread a"], ["Approval needed", "Push to main? · Thread a"]]);
    // A usage limit showing as the newest request is no new ask; the open ask still counts.
    h.push(card("a", { ...ask("usage_limit", "Limit reached"), openAsks: 1 }));
    expect(h.shown).toHaveLength(2);
  });

  it("an approval replaced by one with the same text notifies across a reconnect and a cards reset (final review P1)", () => {
    const h = harness();
    const approval = (openedAt: string) => card("a", { ...ask("approval", "Run pnpm test?"), needsYouAt: openedAt });
    h.push(card("a"));
    h.push(approval(at(1)));
    h.connection("closed");
    h.push(approval(at(2)));
    h.connection("open");
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed", "Approval needed"]);
    // A cards reset: the host resends every card before cards_caught_up; the gate waits for it.
    h.resetting(true);
    h.push(approval(at(3)));
    h.resetting(false);
    expect(h.shown).toHaveLength(3);
    // The same ask seen again (a later card change) does not repeat.
    h.push({ ...approval(at(3)), title: "Renamed" });
    expect(h.shown).toHaveLength(3);
  });

  it("a usage limit hiding the ask never hides its replacement nor repeats it when it clears (final review 2)", () => {
    const h = harness();
    const limited = (openedAt: string) => card("a", { ...ask("usage_limit", "Limit reached"), openAsks: 1, needsYouAt: openedAt });
    const approval = (openedAt: string) => card("a", { ...ask("approval", "Run pnpm test?"), needsYouAt: openedAt });
    h.push(card("a"));
    h.push(approval(at(1)));
    expect(h.shown).toHaveLength(1);
    // Replaced while reconnecting, the newest request now a usage limit.
    h.connection("closed");
    h.push(limited(at(2)));
    h.connection("open");
    expect(h.shown).toHaveLength(2);
    // The limit's text is not the ask's.
    expect(h.shown[1]!.body).toBe("Thread a");
    // Replaced again during a cards reset, still behind the limit.
    h.resetting(true);
    h.push(limited(at(3)));
    h.resetting(false);
    expect(h.shown).toHaveLength(3);
    // The limit clears and shows the same ask (same opening time): quiet.
    h.push(approval(at(3)));
    expect(h.shown).toHaveLength(3);
    // First seen behind a limit, then revealed: quiet too.
    h.push(card("b"));
    h.push(card("b", { ...ask("usage_limit", "Limit reached"), openAsks: 1, needsYouAt: at(4) }));
    h.push(card("b", { ...ask("question", "Which branch?"), needsYouAt: at(4) }));
    expect(h.shown).toHaveLength(4);
  });

  it("a usage limit never masks a real open ask (review r1 P1)", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", { ...ask("usage_limit", "Limit reached"), openAsks: 1 }));
    expect(h.shown.map((n) => n.title)).toEqual(["Input needed"]);
    // A limit alone is a result: quiet by default.
    h.push(card("b"));
    h.push(card("b", { status: "needs_you", needsYou: { kind: "usage_limit", summary: "Limit reached" } as ThreadCard["needsYou"] }));
    expect(h.shown).toHaveLength(1);
  });

  it("finished and failed threads notify only with results turned on (default: only what needs you)", () => {
    const h = harness();
    h.push(card("a", { status: "running" }));
    h.push(card("a", { latestRunCompletedAt: at(1) }));
    h.push(card("a", { status: "failed", latestRunCompletedAt: at(2) }));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toHaveLength(0);
    h.prefs.threadAlerts = "needs_you_and_results";
    h.push(card("a", { status: "running", latestRunCompletedAt: at(2) }));
    h.push(card("a", { latestRunCompletedAt: at(3) }));
    h.push(card("a", { latestRunCompletedAt: at(3), title: "same run" }));
    h.push(card("a", { status: "failed", latestRunCompletedAt: at(4) }));
    expect(h.shown.map((n) => [n.title, n.body])).toEqual([["Thread completed", "Thread a"], ["Thread failed", "Thread a"]]);
    expect(h.sounds).toEqual(["completion", "input"]);
  });

  it("a run that ended without completing stays quiet; completed, failed and an unknown outcome on an older card notify (v1 ProjectionRunNotification.ts:109-119)", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    h.push(card("a", { status: "running" }));
    for (const [n, outcome] of [[1, "interrupted"], [2, "stopped_by_person"], [3, "unknown"], [4, "someday_new"]] as const) {
      h.push(card("a", { latestRunCompletedAt: at(n), latestRunOutcome: outcome }));
      h.push(card("a", { status: "running", latestRunCompletedAt: at(n), latestRunOutcome: outcome }));
    }
    expect(h.shown).toHaveLength(0);
    h.push(card("a", { latestRunCompletedAt: at(5), latestRunOutcome: "completed" }));
    h.push(card("a", { status: "running", latestRunCompletedAt: at(5), latestRunOutcome: "completed" }));
    h.push(card("a", { status: "failed", latestRunCompletedAt: at(6), latestRunOutcome: "failed" }));
    h.push(card("a", { status: "running", latestRunCompletedAt: at(6) }));
    h.push(card("a", { latestRunCompletedAt: at(7) }));
    expect(h.shown.map((n) => n.title)).toEqual(["Thread completed", "Thread failed", "Thread completed"]);
  });

  it("clicking a notification brings the window forward and opens that thread", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("question", "Which branch?")));
    h.shown[0]!.click();
    expect(h.reveals).toBe(1);
    expect(h.opened).toEqual(["a"]);
  });

  it("the thread on screen never alerts while the window has focus; other threads only sound (v1: no system alert while focused)", () => {
    const h = harness();
    h.push(card("a"), card("b"));
    h.page.focused = true;
    h.page.open = ["a"];
    h.push(card("a", ask("approval", "Run it")));
    expect(h.sounds).toEqual([]);
    h.push(card("b", ask("approval", "Run it")));
    expect(h.sounds).toEqual(["input"]);
    expect(h.shown).toHaveLength(0);
    // Looking at another app: the open thread notifies like any other.
    h.page.focused = false;
    h.push(card("a", ask("approval", "Run it", 2)));
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed"]);
  });

  it("follows the four modes: off is silent, sound only never shows, notifications only never sounds", () => {
    for (const [mode, shows, sounds] of [["off", 0, 0], ["sound", 0, 1], ["notifications", 1, 0], ["notifications-and-sound", 1, 1]] as const) {
      const h = harness({ mode });
      h.push(card("a"));
      h.push(card("a", ask("approval", "Run it")));
      expect([mode, h.shown.length, h.sounds.length]).toEqual([mode, shows, sounds]);
      h.stop();
    }
  });

  it("applies all four sound modes to completions, focused background threads, open threads, and outage summaries (S19)", () => {
    for (const [mode, expectedBanners, expectedSounds] of [
      ["off", 0, []],
      ["notifications", 2, []],
      ["sound", 0, ["input", "completion"]],
      ["notifications-and-sound", 2, ["input", "completion"]],
    ] as const) {
      // Unfocused: input ask + completed run (results on)
      const h = harness({ mode, threadAlerts: "needs_you_and_results" });
      h.push(card("a", { status: "running" }), card("b", { status: "running" }));
      h.push(card("a", ask("question", "Which branch?")));
      h.push(card("b", { status: "idle", latestRunCompletedAt: at(1), latestRunOutcome: "completed" }));
      expect([mode, h.shown.length, h.sounds]).toEqual([mode, expectedBanners, [...expectedSounds]]);
      // Focused on thread "a": open thread stays silent in all 4 modes; another thread "b" sounds only in sound modes, never shows a banner.
      h.page.focused = true;
      h.page.open = ["a"];
      const beforeShown = h.shown.length;
      const beforeSounds = h.sounds.length;
      h.push(card("a", ask("approval", "Open thread ask", 2)));
      expect([h.shown.length, h.sounds.length]).toEqual([beforeShown, beforeSounds]);
      h.push(card("b", { status: "running", latestRunCompletedAt: at(1) }));
      h.push(card("b", { status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }));
      expect(h.shown.length).toBe(beforeShown);
      expect(h.sounds.slice(beforeSounds)).toEqual(mode === "sound" || mode === "notifications-and-sound" ? ["completion"] : []);
      // Outage summary while unfocused: respects banner and sound flags independently for all 4 modes.
      h.page.focused = false;
      h.page.open = [];
      const preOutageShown = h.shown.length;
      const preOutageSounds = h.sounds.length;
      h.push(card("c", { status: "running" }), card("d", { status: "running" }));
      h.connection("closed");
      h.push(
        card("c", { status: "idle", latestRunCompletedAt: at(3), latestRunOutcome: "completed" }),
        card("d", { status: "idle", latestRunCompletedAt: at(4), latestRunOutcome: "completed" }),
      );
      h.connection("open");
      expect(h.shown.length - preOutageShown).toBe(mode === "notifications" || mode === "notifications-and-sound" ? 1 : 0);
      expect(h.sounds.slice(preOutageSounds)).toEqual(mode === "sound" || mode === "notifications-and-sound" ? ["completion"] : []);
      h.stop();
    }
  });

  it("switching mode clears pending desktop notifications and cancels in-flight sound playback (v1 applyMode)", () => {
    const h = harness({ mode: "notifications-and-sound" });
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it")));
    expect(h.shown).toHaveLength(1);
    expect(h.shown[0]!.closed).toBe(false);
    expect(h.soundChecks[0]!.shouldPlay()).toBe(true);
    // Switching to "sound" closes pending desktop banners while keeping audio enabled.
    h.setMode("sound");
    expect(h.shown[0]!.closed).toBe(true);
    expect(h.soundChecks[0]!.shouldPlay()).toBe(true);
    // Switching to "notifications" disables in-flight sound playback.
    h.setMode("notifications");
    expect(h.soundChecks[0]!.shouldPlay()).toBe(false);
    // Switching to "off" closes newly opened banners and keeps sound disabled.
    h.push(card("a", ask("approval", "Run it again", 2)));
    expect(h.shown).toHaveLength(2);
    expect(h.shown[1]!.closed).toBe(false);
    h.setMode("off");
    expect(h.shown[1]!.closed).toBe(true);
    expect(h.soundChecks[0]!.shouldPlay()).toBe(false);
    h.stop();
  });

  it("needs notification permission for a system alert; the sound still plays", () => {
    const h = harness();
    h.page.permission = "default";
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it")));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toEqual(["input"]);
  });

  it("a snoozed thread finishing stays quiet; an approval wakes it (host snooze rule)", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    const snoozed = { snoozedUntil: at(600), snoozedAt: at(0) };
    h.push(card("a", { ...snoozed, status: "running" }));
    h.push(card("a", { ...snoozed, latestRunCompletedAt: at(5) }));
    expect(h.shown).toHaveLength(0);
    h.push(card("a", { ...snoozed, ...ask("approval", "Run it"), needsYouAt: at(6) }));
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed"]);
    // An old question snoozed as "ask me later" stays snoozed; a newer one wakes.
    expect(cardSnoozed(card("q", { ...snoozed, ...ask("question", "?"), needsYouAt: at(-1) }), Date.parse(at(60)))).toBe(true);
    expect(cardSnoozed(card("q", { ...snoozed, ...ask("question", "?"), needsYouAt: at(1) }), Date.parse(at(60)))).toBe(false);
  });

  it("archived threads and side chats stay quiet", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    h.push(card("a", { archivedAt: at(0) }), card("s", { sideChatOf: "a" }));
    h.push(card("a", { archivedAt: at(0), ...ask("approval", "Run it") }), card("s", { sideChatOf: "a", ...ask("approval", "Run it") }));
    expect(h.shown).toHaveLength(0);
  });

  it("an ask opened while disconnected notifies after the reconnect, once", () => {
    const h = harness();
    h.push(card("a"));
    h.connection("closed");
    h.push(card("a", ask("approval", "Run it")));
    expect(h.shown).toHaveLength(0);
    h.connection("open");
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed"]);
    h.connection("closed");
    h.connection("open");
    expect(h.shown).toHaveLength(1);
  });

  it("results from an outage collapse into one summary banner and one sound; asks still show one by one (owner)", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    h.push(card("a", { status: "running" }), card("b", { status: "running" }), card("c", { status: "running" }), card("d", { status: "running" }), card("q"));
    h.connection("closed");
    h.push(
      card("a", { latestRunCompletedAt: at(1), latestRunOutcome: "completed" }),
      card("b", { latestRunCompletedAt: at(2), latestRunOutcome: "completed" }),
      card("c", { status: "failed", latestRunCompletedAt: at(3), latestRunOutcome: "failed" }),
      card("d", { latestRunCompletedAt: at(4), latestRunOutcome: "completed" }),
      card("q", ask("question", "Which branch?")),
    );
    h.connection("open");
    expect(h.shown.map((n) => [n.title, n.body])).toEqual([
      ["Input needed", "Which branch? · Thread q"],
      ["3 threads finished, 1 failed", "Thread a, Thread b, Thread c and 1 more"],
    ]);
    expect(h.sounds).toEqual(["input", "completion"]);
    h.shown[1]!.click();
    expect(h.opened).toEqual(["a"]);
    // One result after an outage shows as itself.
    h.push(card("a", { status: "running", latestRunCompletedAt: at(1) }));
    h.connection("closed");
    h.push(card("a", { latestRunCompletedAt: at(9), latestRunOutcome: "completed" }));
    h.connection("open");
    expect(h.shown.at(-1)!.title).toBe("Thread completed");
    // Live results (no outage) still show one per thread.
    h.push(card("b", { status: "running", latestRunCompletedAt: at(2) }), card("d", { status: "running", latestRunCompletedAt: at(4) }));
    h.push(card("b", { latestRunCompletedAt: at(10), latestRunOutcome: "completed" }), card("d", { latestRunCompletedAt: at(11), latestRunOutcome: "completed" }));
    expect(h.shown.slice(-2).map((n) => n.title)).toEqual(["Thread completed", "Thread completed"]);
  });

  it("the outage summary judges each result's banner by its own rule (review P1 on fa50473)", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const work = (id: string, patch: Partial<ThreadCard> = {}) => card(id, { kind: "worker", title: "Work " + id, parent: { threadId: "bot" } as ThreadCard["parent"], ...patch });
    // Focused on another thread: thread results only sound (v1: no thread banner while focused), bot results still show.
    const h = harness({ bots, threadAlerts: "needs_you_and_results", botAlerts: "needs_you_and_results" });
    h.push(card("bot", { kind: "bot", botId: "builder" }), work("w1", { status: "running" }), work("w2", { status: "running" }), card("u", { status: "running" }), card("x"));
    h.connection("closed");
    h.push(work("w1", { latestRunCompletedAt: at(1), latestRunOutcome: "completed" }), work("w2", { latestRunCompletedAt: at(2), latestRunOutcome: "completed" }), card("u", { latestRunCompletedAt: at(3), latestRunOutcome: "completed" }));
    h.page.focused = true;
    h.page.open = ["x"];
    h.connection("open");
    expect(h.shown.map((n) => [n.title, n.body])).toEqual([["2 threads finished", "Work w1, Work w2"]]);
    expect(h.sounds).toEqual(["completion"]);
    // Thread banners off and the window away: one bot result shows on its own, thread results are not pulled in.
    const g = harness({ bots, mode: "sound", threadAlerts: "needs_you_and_results", botAlerts: "needs_you_and_results" });
    g.push(card("bot", { kind: "bot", botId: "builder" }), work("w1", { status: "running" }), card("u1", { status: "running" }), card("u2", { status: "running" }));
    g.connection("closed");
    g.push(work("w1", { latestRunCompletedAt: at(1), latestRunOutcome: "completed" }), card("u1", { latestRunCompletedAt: at(2), latestRunOutcome: "completed" }), card("u2", { latestRunCompletedAt: at(3), latestRunOutcome: "completed" }));
    g.connection("open");
    expect(g.shown.map((n) => n.title)).toEqual(["Builder finished"]);
    expect(g.sounds).toEqual(["completion"]);
    g.shown[0]!.click();
    expect(g.opened).toEqual(["w1"]);
  });

  it("routes follow a renamed bot and a removed bot thread for unchanged work (review P2 on fa50473)", () => {
    const h = harness({ bots: { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile } });
    const worker = card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"] });
    h.push(card("bot", { kind: "bot", botId: "builder" }), worker);
    h.setBots({ builder: { botId: "builder", name: "Shipper", sessionThreadId: "bot" } as BotProfile });
    h.push(card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("approval", "Push?") }));
    expect(h.shown.map((n) => n.title)).toEqual(["Shipper needs approval"]);
    // The bot's thread goes away: its unchanged work now alerts as a plain thread.
    const other = card("w2", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"] });
    h.push(other);
    h.remove("bot");
    h.push(card("w2", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("approval", "Merge?") }));
    expect(h.shown.at(-1)!.title).toBe("Approval needed");
  });

  it("the outage summary counts usage limits on their own (review P2 on ef7fe8a)", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    const limit = (id: string) => card(id, { status: "needs_you", needsYou: { kind: "usage_limit", summary: "Limit reached" } as ThreadCard["needsYou"], latestRunCompletedAt: at(5) });
    h.push(card("a", { status: "running" }), card("b", { status: "running" }), card("c", { status: "running" }));
    h.connection("closed");
    h.push(limit("a"), limit("b"));
    h.connection("open");
    expect(h.shown.map((n) => n.title)).toEqual(["2 threads hit a usage limit"]);
    // Live: a runs again; then an outage in which c finishes and a hits a new limit.
    h.push(card("a", { status: "running", latestRunCompletedAt: at(5) }));
    h.connection("closed");
    h.push(card("c", { latestRunCompletedAt: at(6), latestRunOutcome: "completed" }), card("a", { status: "needs_you", needsYou: { kind: "usage_limit", summary: "Limit reached" } as ThreadCard["needsYou"], latestRunCompletedAt: at(7) }));
    h.connection("open");
    expect(h.shown.at(-1)!.title).toBe("1 thread finished, 1 hit a usage limit");
  });

  it("with results off, an outage's results stay silent and its asks still notify", () => {
    const h = harness();
    h.push(card("a", { status: "running" }), card("b", { status: "running" }), card("q"));
    h.connection("closed");
    h.push(card("a", { latestRunCompletedAt: at(1), latestRunOutcome: "completed" }), card("b", { latestRunCompletedAt: at(2), latestRunOutcome: "completed" }), card("q", ask("approval", "Run it?")));
    h.connection("open");
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed"]);
  });

  it("window focus closes the system notifications still showing (v1 clearPending)", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it")));
    h.focus();
    expect(h.shown[0]!.closed).toBe(true);
  });

  it("bots alert with v1's bot rules: needs-you by default, results with needs_you_and_results, off silences", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const botCard = (patch: Partial<ThreadCard> = {}) => card("bot", { kind: "bot", botId: "builder", ...patch });
    const worker = (patch: Partial<ThreadCard> = {}) => card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...patch });
    const h = harness({ bots, mode: "off" });
    h.push(botCard(), worker({ status: "running" }));
    h.push(worker({ ...ask("approval", "Push?") }));
    h.push(botCard({ ...ask("signin", "Sign in to GitHub") }));
    h.push(worker({ latestRunCompletedAt: at(3) }));
    // OS-SOUND (docs/design/os-side-effects.md): a banner never plays the OS sound; GOAT's own sound setting decides.
    expect(h.shown.map((n) => [n.title, n.silent])).toEqual([["Builder needs approval", true], ["Builder needs you to sign in", true]]);
    h.prefs.botAlerts = "needs_you_and_results";
    h.push(worker({ status: "running", latestRunCompletedAt: at(3) }));
    h.push(worker({ latestRunCompletedAt: at(4) }));
    // The bot's own thread finishing a reply is its chat, not a result.
    h.push(botCard({ status: "running" }));
    h.push(botCard({ latestRunCompletedAt: at(5) }));
    expect(h.shown.map((n) => n.title).slice(2)).toEqual(["Builder finished"]);
    h.prefs.botAlerts = "off";
    h.push(worker({ ...ask("question", "Which repo?") }));
    expect(h.shown).toHaveLength(3);
    // Mode off: no GOAT sound either (OS-SOUND).
    expect(h.sounds).toEqual([]);
  });

  it("bot alerts play GOAT's own sound when the sound mode is on, and never the OS sound", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const worker = (patch: Partial<ThreadCard> = {}) => card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...patch });
    for (const [mode, sounds] of [["notifications-and-sound", ["input"]], ["sound", ["input"]], ["notifications", []], ["off", []]] as const) {
      const h = harness({ bots, mode });
      h.push(card("bot", { kind: "bot", botId: "builder" }), worker({ status: "running" }));
      h.push(worker({ ...ask("approval", "Push?") }));
      expect([mode, h.sounds]).toEqual([mode, [...sounds]]);
      expect(h.shown.every((n) => n.silent === true)).toBe(true);
    }
  });

  it("work first seen before its bot's thread arrives still alerts as bot work once the bot's card lands", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const h = harness({ bots });
    const worker = card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"] });
    h.push(worker);
    h.push(card("bot", { kind: "bot", botId: "builder" }));
    h.push(card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("approval", "Push?") }));
    expect(h.shown.map((n) => n.title)).toEqual(["Builder needs approval"]);
  });

  it("work under a bot without a profile alerts with the bot thread's current title (review P2 on 6fafef4)", () => {
    const h = harness({ bots: {} });
    h.push(card("bot", { kind: "bot", botId: "builder", title: "Builder" }), card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"] }));
    h.push(card("bot", { kind: "bot", botId: "builder", title: "Shipper" }));
    h.push(card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("approval", "Push?") }));
    expect(h.shown.map((n) => n.title)).toEqual(["Shipper needs approval"]);
  });

  it("a thread recreated under the same id starts fresh: its first new ask notifies (review P2 on 99350ad)", () => {
    const h = harness();
    h.push(card("a", { epoch: "e1" }));
    h.push(card("a", { epoch: "e1", ...ask("approval", "Run it?") }));
    expect(h.shown).toHaveLength(1);
    // Deleted, then recreated with a new log epoch: the old ask:1 must not hide the new thread's first ask.
    h.remove("a");
    h.push(card("a", { epoch: "e2" }));
    h.push(card("a", { epoch: "e2", ...ask("approval", "Run it?") }));
    expect(h.shown).toHaveLength(2);
    // Recreated without a published gap (the id never left a snapshot).
    h.push(card("a", { epoch: "e3" }));
    h.push(card("a", { epoch: "e3", ...ask("approval", "Run it?") }));
    expect(h.shown).toHaveLength(3);
  });

  it("a thread recreated during an outage whose first card already asks notifies once, and an old completion stays quiet (review P1 on ef7fe8a)", () => {
    const h = harness({ threadAlerts: "needs_you_and_results" });
    h.push(card("a", { epoch: "e1", latestRunCompletedAt: at(1), latestRunOutcome: "completed" }));
    h.connection("closed");
    h.push(card("a", { epoch: "e2", ...ask("approval", "Run it?"), needsYouAt: at(3) }));
    h.connection("open");
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed"]);
    // Recreated with a finished run and nothing open: quiet (a first look at the new thread, not a result we saw happen).
    h.connection("closed");
    h.push(card("a", { epoch: "e3", latestRunCompletedAt: at(4), latestRunOutcome: "completed" }));
    h.connection("open");
    expect(h.shown).toHaveLength(1);
  });

  // #5671: a thread created while the window is hidden whose first run ends before any running card reaches the
  // coordinator (wakes are coalesced, hidden-window timers throttled) still posts its one completion banner. Only a card
  // this host made after the coordinator went live, named by an incremental watcher wake, counts as new.
  describe("a thread created and finished between two looks (#5671)", () => {
    const live = (ms: number) => new Date(Date.parse(at(60)) + ms).toISOString();
    const fast = (id: string, patch: Partial<ThreadCard> = {}) =>
      card(id, { createdAt: live(1_000), latestRunCompletedAt: live(2_200), latestRunOutcome: "completed", ...patch } as Partial<ThreadCard>);

    it("notifies the fast first completion once", () => {
      const h = harness({ threadAlerts: "needs_you_and_results", watchCards: true });
      h.push(card("old"));
      h.push(fast("new", { title: "RESTARTOK" }));
      expect(h.shown.map((n) => [n.title, n.body])).toEqual([["Thread completed", "RESTARTOK"]]);
      h.push(fast("new", { title: "RESTARTOK", updatedAt: live(3_000) }));
      expect(h.shown).toHaveLength(1);
    });

    it("notifies a new thread's first ask, and a run first seen running only once", () => {
      const h = harness({ threadAlerts: "needs_you_and_results", watchCards: true });
      h.push(card("old"));
      h.push(card("ask", { createdAt: live(1_000), ...ask("approval", "Run tests") } as Partial<ThreadCard>));
      h.push(card("slow", { createdAt: live(1_000), status: "running" } as Partial<ThreadCard>));
      h.push(fast("slow"));
      expect(h.shown.map((n) => n.title)).toEqual(["Approval needed", "Thread completed"]);
    });

    it("stays quiet for a remote machine's card, an older thread, a copied completion, a snapshot-wide look and an outage", () => {
      const h = harness({ threadAlerts: "needs_you_and_results", watchCards: true });
      h.push(card("old"));
      h.push(fast("remote", { machine: { nodeId: "node-b", name: "B" } } as Partial<ThreadCard>));
      h.push(fast("before", { createdAt: live(-1) }));
      h.push(fast("fork", { latestRunCompletedAt: live(500) }));
      h.push(card("unknown-age", { latestRunCompletedAt: live(2_200), latestRunOutcome: "completed" }));
      // A wake that names no cards (a reset, a machine's replay) is a look at everything, not a live change.
      h.pushAll(fast("snapshot"));
      h.connection("closed");
      h.push(fast("outage"));
      h.connection("open");
      expect(h.shown).toEqual([]);
    });

    it("keeps today's rule without card watcher wakes (a first sighting stays silent)", () => {
      const h = harness({ threadAlerts: "needs_you_and_results" });
      h.push(card("old"));
      h.push(fast("new"));
      expect(h.shown).toEqual([]);
    });
  });

  it("speaks background status changes and keeps the open thread quiet (v1 announcer)", () => {
    const h = harness({ mode: "off" });
    h.push(card("a", { title: "Fix tests" }), card("b", { title: "Docs" }));
    h.page.open = ["b"];
    h.push(card("a", { title: "Fix tests", ...ask("approval", "Run it") }), card("b", { title: "Docs", ...ask("approval", "Run it") }));
    expect(h.spoken).toEqual(["Needs approval: Fix tests"]);
    h.push(card("a", { title: "Fix tests", latestRunCompletedAt: at(9) }));
    expect(h.spoken.at(-1)).toBe("Done: Fix tests");
    // A stopped background run is announced as stopped, never done (bundle review P2); an unknown outcome says nothing.
    h.push(card("a", { title: "Fix tests", status: "running", latestRunCompletedAt: at(9) }));
    h.push(card("a", { title: "Fix tests", latestRunCompletedAt: at(10), latestRunOutcome: "stopped_by_person" }));
    expect(h.spoken.at(-1)).toBe("Stopped: Fix tests");
    const before = h.spoken.length;
    h.push(card("a", { title: "Fix tests", status: "running", latestRunCompletedAt: at(10) }));
    h.push(card("a", { title: "Fix tests", latestRunCompletedAt: at(11), latestRunOutcome: "unknown" }));
    expect(h.spoken).toHaveLength(before);
  });

  it("suppresses coordinator sound playback when the active sound preset is 'none' for completed or needs-input", () => {
    const h = harness({
      mode: "notifications-and-sound",
      threadAlerts: "needs_you_and_results",
      soundPresets: { completed: "none", needsInput: "bell" },
    });
    h.push(card("a", { status: "running" }), card("b", { status: "running" }));

    // Completion with completed="none" shows banner but plays zero sound.
    h.push(card("a", { status: "idle", latestRunCompletedAt: at(1), latestRunOutcome: "completed" }));
    expect(h.shown.map((n) => n.title)).toEqual(["Thread completed"]);
    expect(h.sounds).toEqual([]);

    // Needs-input with needsInput="bell" still plays sound.
    h.push(card("b", ask("approval", "Deploy?")));
    expect(h.sounds).toEqual(["input"]);

    // Outage result summary with completed="none" stays silent too.
    h.push(card("a", { status: "running", latestRunCompletedAt: at(1) }));
    h.connection("closed");
    h.push(card("a", { status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }));
    h.connection("open");
    expect(h.sounds).toEqual(["input"]);

    // Switching needsInput to "none" suppresses input sounds while restoring completed plays completion sounds.
    h.prefs.soundPresets = { completed: "ping", needsInput: "none" };
    h.push(card("b", ask("question", "Which env?", 2)));
    expect(h.sounds).toEqual(["input"]);
    h.push(card("a", { status: "running", latestRunCompletedAt: at(2) }));
    h.push(card("a", { status: "idle", latestRunCompletedAt: at(3), latestRunOutcome: "completed" }));
    expect(h.sounds).toEqual(["input", "completion"]);
    h.stop();
  });

  it("synthesizes distinct Web Audio oscillator frequencies per audible preset and skips audio for 'none'", async () => {
    const recorded: Array<{ readonly frequencies: number[]; readonly waveforms: OscillatorType[] }> = [];
    let currentFrequencies: number[] = [];
    let currentWaveforms: OscillatorType[] = [];

    class SynthMockAudioContext {
      state: AudioContextState = "running";
      currentTime = 1.5;
      destination = {};
      resume = vi.fn(async () => {
        this.state = "running";
      });
      createOscillator() {
        const osc = {
          type: "sine" as OscillatorType,
          frequency: {
            setValueAtTime: (value: number) => {
              currentFrequencies.push(value);
            },
          },
          connect: vi.fn(),
          start: vi.fn(() => {
            currentWaveforms.push(osc.type);
          }),
          stop: vi.fn(),
        };
        return osc;
      }
      createGain() {
        return {
          gain: {
            setValueAtTime: vi.fn(),
            exponentialRampToValueAtTime: vi.fn(),
          },
          connect: vi.fn(),
        };
      }
    }

    vi.stubGlobal("AudioContext", SynthMockAudioContext);
    __resetSoundPresetAudioForTests();
    try {
      const fallback = vi.fn(async () => {});
      const audiblePresets: readonly AudibleNotificationSoundPreset[] = ["chime", "subtle", "bell", "ping"];

      // "none" never creates oscillators or invokes fallback.
      currentFrequencies = [];
      currentWaveforms = [];
      expect(await playPresetNotificationSound("none", "completion", () => true, fallback)).toBe(false);
      expect(await playPresetNotificationSound("none", "input", () => true, fallback)).toBe(false);
      expect(currentFrequencies).toEqual([]);
      expect(fallback).not.toHaveBeenCalled();

      // Each audible preset schedules its distinct profile frequencies for completion and input.
      const completionSignatures = new Set<string>();
      const inputSignatures = new Set<string>();
      for (const preset of audiblePresets) {
        for (const kind of ["completion", "input"] as const) {
          currentFrequencies = [];
          currentWaveforms = [];
          const played = await playPresetNotificationSound(preset, kind, () => true, fallback);
          expect(played).toBe(true);
          const expectedFreqs = SOUND_PRESET_PROFILES[preset][kind].map((step) => step.frequencyHz);
          expect(currentFrequencies).toEqual(expectedFreqs);
          recorded.push({ frequencies: [...currentFrequencies], waveforms: [...currentWaveforms] });
          const sig = currentFrequencies.join(",");
          if (kind === "completion") completionSignatures.add(sig);
          else inputSignatures.add(sig);
        }
      }

      expect(completionSignatures.size).toBe(audiblePresets.length);
      expect(inputSignatures.size).toBe(audiblePresets.length);
      expect(fallback).not.toHaveBeenCalled();

      // Coordinator drives Web Audio synthesis directly with the chosen preset when AudioContext has oscillators.
      currentFrequencies = [];
      currentWaveforms = [];
      const h = harness({
        mode: "sound",
        threadAlerts: "needs_you_and_results",
        soundPresets: { completed: "ping", needsInput: "subtle" },
      });
      h.push(card("x", { status: "running" }));
      h.push(card("x", { status: "idle", latestRunCompletedAt: at(1), latestRunOutcome: "completed" }));
      expect(currentFrequencies).toEqual(SOUND_PRESET_PROFILES.ping.completion.map((s) => s.frequencyHz));
      expect(h.sounds).toEqual([]);
      h.stop();
    } finally {
      __resetSoundPresetAudioForTests();
      vi.unstubAllGlobals();
    }
  });
});

describe("where a notification opens (P5-N)", () => {
  it("a bot's own thread opens bot home, work under a bot opens in its right panel, any other thread in thread mode", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const machine = { nodeId: "peer", name: "Peer" };
    const remote = threadKey("bot", machine);
    const cards = {
      [remote]: card("bot", { kind: "bot", botId: "builder", machine }),
      bot: card("bot", { kind: "bot", botId: "builder" }),
      w: card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"] }),
      u: card("u"),
    };
    expect(openThreadPatch(remote, { cards, bots })).toEqual({ mode: "threads", threadId: remote });
    expect(openThreadPatch("bot", { cards, bots })).toEqual({ mode: "bots", botId: "builder", panelThreadId: null });
    expect(openThreadPatch("w", { cards, bots })).toEqual({ mode: "bots", botId: "builder", panelThreadId: "w", panelOpen: true });
    expect(openThreadPatch("u", { cards, bots })).toEqual({ mode: "threads", threadId: "u" });
  });
});

describe("notification preferences (P5-N)", () => {
  const memory = () => {
    const data = new Map<string, string>();
    return { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => void data.set(k, v) };
  };
  it("defaults to needs-you for threads and bots and keeps choices on this device", () => {
    const storage = memory();
    const prefs = new NotificationPrefs(storage);
    expect(prefs.get()).toEqual({
      mode: "notification",
      soundPresets: { completed: "chime", needsInput: "bell" },
      threadAlerts: "needs_you",
      botAlerts: "needs_you",
      botAlertsOnHost: false,
      hostNotifications: {
        turnCompleteMode: "unfocused",
        phoneOnlyWhenAway: true,
        awayAfterSecs: 60,
        heldEscalationSecs: 30,
        muteExemptNeedsYou: true,
      },
      hostNotificationsOnHost: false,
    });
    prefs.setThreadAlerts("needs_you_and_results");
    expect(new NotificationPrefs(storage).threadAlerts()).toBe("needs_you_and_results");
  });
  it("bot alerts follow the host while it serves settings and are saved there; a refused feed keeps the local choice", async () => {
    const prefs = new NotificationPrefs(memory());
    let watcher: (s: { goatBotAlerts: string } | null) => void = () => {};
    const command = vi.fn(async () => ({ type: "command_result" as const, reqId: "r", ok: true }));
    const host = { watchSettings: (cb: typeof watcher) => { watcher = cb; return () => {}; }, command };
    await prefs.setBotAlerts(host as never, "off");
    expect(command).not.toHaveBeenCalled();
    prefs.attach(host as never);
    watcher(null);
    expect(prefs.botAlerts()).toBe("off");
    watcher({ goatBotAlerts: "needs_you_and_results" });
    expect(prefs.get()).toMatchObject({ botAlerts: "needs_you_and_results", botAlertsOnHost: true });
    await prefs.setBotAlerts(host as never, "needs_you");
    expect(command).toHaveBeenCalledWith({ type: "update_settings", goatBotAlerts: "needs_you" });
  });
});

describe("needs-you banners follow the request on every device (PRD part6 done condition 8)", () => {
  it("an ask answered elsewhere closes its system notification here", () => {
    const h = harness();
    h.push(card("a"), card("b"));
    h.push(card("a", ask("approval", "Run it")));
    h.push(card("b", ask("question", "Which branch?")));
    expect(h.shown.map((n) => [n.title, n.closed])).toEqual([["Approval needed", false], ["Input needed", false]]);
    // Answered on another device: the host's card says the ask is closed; only that thread's banner goes.
    h.push(card("a", { status: "running" }));
    expect(h.shown.map((n) => n.closed)).toEqual([true, false]);
  });

  it("the banner stays while the thread still has an ask open, and closes with the last one", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it", 1)));
    h.push(card("a", ask("approval", "Run it again", 2)));
    expect(h.shown).toHaveLength(2);
    h.push(card("a", ask("approval", "Run it again", 1)));
    expect(h.shown.map((n) => n.closed)).toEqual([true, false]);
    h.push(card("a", { status: "idle" }));
    expect(h.shown.map((n) => n.closed)).toEqual([true, true]);
  });

  it("an ask closed while this device was offline closes its banner when the cards are back", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it")));
    h.connection("closed");
    h.push(card("a", { status: "running" }));
    expect(h.shown[0]!.closed).toBe(false);
    h.connection("open");
    expect(h.shown[0]!.closed).toBe(true);
  });

  it("a bot's ask banner closes when the ask is answered elsewhere", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const worker = (patch: Partial<ThreadCard> = {}) => card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...patch });
    const h = harness({ bots });
    h.push(card("bot", { kind: "bot", botId: "builder" }), worker());
    h.push(worker(ask("approval", "Push?")));
    expect(h.shown.map((n) => [n.title, n.closed])).toEqual([["Builder needs approval", false]]);
    h.push(worker({ status: "running" }));
    expect(h.shown[0]!.closed).toBe(true);
  });

  it("a deleted thread's ask banner closes", () => {
    const h = harness();
    h.push(card("a"));
    h.push(card("a", ask("approval", "Run it")));
    h.remove("a");
    expect(h.shown[0]!.closed).toBe(true);
  });

  it("a request already closed when its card arrives never notifies, also after an outage", () => {
    const h = harness();
    h.push(card("a"));
    // Opened and answered elsewhere while this device was away: the card it gets back has nothing open.
    h.connection("closed");
    h.push(card("a", ask("approval", "Run it")));
    h.push(card("a", { status: "running" }));
    h.connection("open");
    // A card first seen after its ask closed.
    h.push(card("late", { status: "running" }));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toHaveLength(0);
  });
});

describe("needs-you banners closed some other way are forgotten (light check P2 on b02bc3d7c)", () => {
  it("a banner closed by focus, a click or a newer banner is not closed again when the ask resolves", () => {
    const h = harness();
    h.push(card("a"), card("b"), card("c"));
    // Focus closes it (v1 clearPending).
    h.push(card("a", ask("approval", "Run it")));
    h.focus();
    h.page.focused = false;
    // A click closes it.
    h.push(card("b", ask("approval", "Run it")));
    h.shown[1]!.click();
    // A newer banner for the same thread replaces it (one banner per thread tag).
    h.push(card("c", ask("approval", "Run it", 1)));
    h.push(card("c", ask("approval", "Run it again", 2)));
    expect(h.shown.map((n) => n.closes)).toEqual([1, 1, 1, 0]);
    h.push(card("a", { status: "running" }), card("b", { status: "running" }), card("c", { status: "running" }));
    expect(h.shown.map((n) => n.closes)).toEqual([1, 1, 1, 1]);
  });
});

it("keeps the remote approval banner and its click target on the owning machine", () => {
  const h = harness();
  const machine = { nodeId: "peer", name: "Peer" };
  h.push(card("shared"), card("shared", { machine }));
  h.push(card("shared", { ...ask("approval", "Remote approval"), machine }));
  expect(h.shown).toHaveLength(1);
  h.push(card("shared", ask("question", "Local question")));
  expect(h.shown).toHaveLength(2);
  expect(h.shown[0]!.closed).toBe(false);
  h.shown[0]!.click();
  expect(h.opened).toEqual([threadKey("shared", machine)]);
  h.stop();
});

describe("Slice N-0 cross-surface notification fixes", () => {
  it("threadsOnScreen includes splitThreadId in bots mode and the active Inbox detail thread in inbox mode", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot-main" } as BotProfile };
    const state = {
      cards: { "bot-main": card("bot-main", { kind: "bot", botId: "builder" }) },
      bots,
    };
    expect(
      threadsOnScreen(
        { ...DEFAULT_UI, mode: "bots", botId: "builder", panelOpen: true, panelThreadId: "worker-1", splitThreadId: "split-1" },
        state,
      ),
    ).toEqual(["bot-main", "worker-1", "split-1"]);

    setActiveInboxThreadId("inbox-thread-1");
    try {
      expect(threadsOnScreen({ ...DEFAULT_UI, mode: "inbox" }, state)).toEqual(["inbox-thread-1"]);
    } finally {
      setActiveInboxThreadId(null);
    }
    expect(threadsOnScreen({ ...DEFAULT_UI, mode: "inbox" }, state)).toEqual([]);
  });

  it("suppresses OS banners and completion sounds while focused on Inbox, and silences the selected item completely", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const h = harness({ bots, threadAlerts: "needs_you_and_results", botAlerts: "needs_you_and_results" });
    h.push(
      card("bot", { kind: "bot", botId: "builder" }),
      card("w-selected", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], status: "running" }),
      card("w-other", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], status: "running" }),
      card("u-done", { status: "running" }),
    );
    h.page.focused = true;
    h.page.inboxFocused = true;
    h.page.open = ["w-selected"];

    // Selected inbox item: banner OFF and sound OFF.
    h.push(card("w-selected", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("approval", "Push?") }));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toEqual([]);

    // Non-selected completion while triaging Inbox: banner OFF and completion sound OFF.
    h.push(card("u-done", { status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toEqual([]);

    // Non-selected bot needs_you while triaging Inbox: OS banner OFF, optional needs-input sound ON.
    h.push(card("w-other", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("question", "Branch?") }));
    expect(h.shown).toHaveLength(0);
    expect(h.sounds).toEqual(["input"]);
    h.stop();
  });

  it("uses hashed 16-hex bot tags, tracks bot banners for focus cleanup, and sets Windows requireInteraction on input+completion", () => {
    const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
    const h = harness({ bots, threadAlerts: "needs_you_and_results", botAlerts: "needs_you_and_results" });
    h.page.windows = true;
    h.push(
      card("bot", { kind: "bot", botId: "builder" }),
      card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], status: "running" }),
      card("u", { status: "running" }),
    );
    h.push(card("u", ask("approval", "Deploy?")));
    h.push(card("w", { kind: "worker", parent: { threadId: "bot" } as ThreadCard["parent"], ...ask("question", "Which env?") }));
    expect(h.shown).toHaveLength(2);
    expect(h.shown[0]!.requireInteraction).toBe(true);
    expect(h.shown[1]!.requireInteraction).toBe(true);
    expect(h.shown[1]!.silent).toBe(true);
    expect(h.shown[1]!.tag).toMatch(/^[0-9a-f]{16}$/);
    // Bot banner is tracked and closes on window focus.
    h.focus();
    expect(h.shown[0]!.closed).toBe(true);
    expect(h.shown[1]!.closed).toBe(true);
    h.stop();
  });
});
