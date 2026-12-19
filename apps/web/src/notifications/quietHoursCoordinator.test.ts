import { describe, expect, it, vi } from "vitest";
import type { HostNotificationSettings, ThreadCard } from "@goat2/contracts-rs";
import { startThreadNotifications, type NotificationEnv } from "./coordinator.ts";
import { NotificationPrefs } from "./prefs.ts";
import { blankCard } from "../host/fakeHost.ts";
import { v1Notifications } from "../surfaces.ts";

const T0 = "2026-11-29T00:00:00.000Z";
const at = (minutes: number) => new Date(Date.parse(T0) + minutes * 60_000).toISOString();

let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, T0, { botId: null, parent: null, model: "m", cwd: "~" }),
  status: "idle",
  appliedSeq: ++written,
  ...patch,
});

const ask = (kind: "approval" | "question", summary: string): Partial<ThreadCard> => ({
  status: "needs_you",
  openAsks: 1,
  needsYou: { kind, summary } as ThreadCard["needsYou"],
});

describe("coordinator host quiet hours & turnCompleteMode policy", () => {
  it("suppresses banners and sounds from non-owned lineage under owned scope", () => {
    const listeners = new Set<() => void>();
    let snapshot = { connection: "open", fromCache: false, state: { cards: {} as Record<string, ThreadCard>, bots: {}, cardsCaughtUp: true } };
    const shown: string[] = [];
    const sounds: string[] = [];
    const stop = startThreadNotifications({
      kit: { ...v1Notifications, mode: () => "notifications-and-sound", subscribe: () => () => {}, playSound: async (kind) => { sounds.push(kind); } },
      source: { getSnapshot: () => snapshot, subscribe: (listener) => { listeners.add(listener); return () => listeners.delete(listener); } },
      env: { now: () => Date.parse(at(60)), focused: () => false, windows: () => false, permission: () => "granted", show: (title) => { shown.push(title); return { close: () => {} }; }, reveal: () => {}, onFocus: () => () => {} },
      threadAlerts: () => "needs_you_and_results", botAlerts: () => "needs_you_and_results",
      soundPresets: () => ({ completed: "chime", needsInput: "bell" }),
      hostNotifications: () => ({ turnCompleteMode: "always", phoneOnlyWhenAway: true, awayAfterSecs: 60, heldEscalationSecs: 30, muteExemptNeedsYou: true, agentScope: "owned_agents_only" }),
      openThreadIds: () => [], open: () => {}, announce: () => {},
    });
    const push = (...cards: ThreadCard[]) => {
      const next = { ...snapshot.state.cards };
      for (const c of cards) next[c.id] = c;
      snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
      for (const l of listeners) l();
    };
    push(card("child", { status: "running", parent: { threadId: "missing" } as ThreadCard["parent"] }), card("own", { status: "running" }));
    push(card("child", { ...ask("question", "External"), parent: { threadId: "missing" } as ThreadCard["parent"] }));
    expect(shown).toHaveLength(0);
    expect(sounds).toHaveLength(0);
    push(card("own", ask("question", "Personal")));
    expect(shown).toHaveLength(1);
    expect(sounds).toEqual(["input"]);
    stop();
  });
  it("mutes completions during quiet hours, respects muteExemptNeedsYou, and enforces turnCompleteMode='off'", () => {
    const listeners = new Set<() => void>();
    let snapshot = {
      connection: "open",
      fromCache: false,
      state: { cards: {} as Record<string, ThreadCard>, bots: {}, cardsCaughtUp: true },
    };
    const shown: Array<{ title: string }> = [];
    const sounds: string[] = [];
    let hostNotifications: HostNotificationSettings = {
      quietHours: { enabled: true, start: "22:00", end: "08:00", timezone: "UTC" },
      turnCompleteMode: "always",
      phoneOnlyWhenAway: true,
      awayAfterSecs: 60,
      heldEscalationSecs: 30,
      muteExemptNeedsYou: true,
    };

    const env: NotificationEnv = {
      now: () => Date.parse(at(60)), // 2026-10-01T00:01:00Z -> inside 22:00-08:00 UTC
      focused: () => false,
      windows: () => false,
      permission: () => "granted",
      show: (title) => {
        shown.push({ title });
        return { close: () => {} };
      },
      reveal: () => {},
      onFocus: () => () => {},
    };

    const stop = startThreadNotifications({
      kit: {
        ...v1Notifications,
        mode: () => "notifications-and-sound",
        subscribe: () => () => {},
        playSound: async (kind) => {
          sounds.push(kind);
        },
      },
      source: {
        getSnapshot: () => snapshot,
        subscribe: (l) => {
          listeners.add(l);
          return () => listeners.delete(l);
        },
      },
      env,
      threadAlerts: () => "needs_you_and_results",
      botAlerts: () => "needs_you_and_results",
      soundPresets: () => ({ completed: "chime", needsInput: "bell" }),
      hostNotifications: () => hostNotifications,
      openThreadIds: () => [],
      inboxFocused: () => false,
      open: () => {},
      announce: () => {},
    });

    const push = (...cards: ThreadCard[]) => {
      const next = { ...snapshot.state.cards };
      for (const c of cards) next[c.id] = c;
      snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
      for (const l of listeners) l();
    };

    push(card("c-1", { status: "running" }), card("c-2", { status: "running" }));
    // Quiet hours mute completion, while muteExemptNeedsYou lets needs_you through.
    push(card("c-1", { status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }));
    expect(shown).toHaveLength(0);
    expect(sounds).toEqual([]);

    push(card("c-2", ask("approval", "Ship?")));
    expect(shown).toHaveLength(1);
    expect(sounds).toEqual(["input"]);

    // With muteExemptNeedsYou=false, quiet hours mute needs_you too.
    hostNotifications = { ...hostNotifications, muteExemptNeedsYou: false };
    push(card("c-3", { status: "running" }));
    push(card("c-3", ask("question", "Continue?")));
    expect(shown).toHaveLength(1);
    expect(sounds).toEqual(["input"]);

    // Outside quiet hours, turnCompleteMode='off' suppresses completions even with needs_you_and_results.
    hostNotifications = {
      ...hostNotifications,
      quietHours: { enabled: false, start: "22:00", end: "08:00", timezone: "UTC" },
      turnCompleteMode: "off",
      muteExemptNeedsYou: true,
    };
    push(card("c-4", { status: "running" }));
    push(card("c-4", { status: "idle", latestRunCompletedAt: at(3), latestRunOutcome: "completed" }));
    expect(shown).toHaveLength(1);
    stop();
  });

  it("NotificationPrefs notifies subscribers when hostNotifications changes", async () => {
    const prefs = new NotificationPrefs(null);
    const updates: HostNotificationSettings[] = [];
    const unsubscribe = prefs.subscribe(() => {
      updates.push(prefs.get().hostNotifications);
    });
    let watcher: ((s: { goatBotAlerts: string; notifications?: HostNotificationSettings } | null) => void) | null = null;
    const command = vi.fn(async (body: { notifications?: HostNotificationSettings }) => {
      if (body.notifications) {
        watcher?.({ goatBotAlerts: "needs_you", notifications: body.notifications });
      }
      return { type: "command_result" as const, reqId: "r", ok: true };
    });
    const host = {
      watchSettings: (cb: NonNullable<typeof watcher>) => {
        watcher = cb;
        cb({ goatBotAlerts: "needs_you", notifications: prefs.get().hostNotifications });
        return () => {};
      },
      command,
    };
    const detach = prefs.attach(host as never);
    const next: HostNotificationSettings = {
      ...prefs.get().hostNotifications,
      quietHours: { enabled: true, start: "22:00", end: "08:00" },
    };
    const err = await prefs.setHostNotifications(host as never, next);
    expect(err).toBeNull();
    expect(prefs.get().hostNotifications.quietHours?.enabled).toBe(true);
    expect(updates.at(-1)?.quietHours?.enabled).toBe(true);
    detach();
    unsubscribe();
  });

  it("enforces turnCompleteMode='long_only' 60s threshold on desktop banners and sounds", () => {
    const listeners = new Set<() => void>();
    let snapshot = {
      connection: "open",
      fromCache: false,
      state: { cards: {} as Record<string, ThreadCard>, bots: {}, cardsCaughtUp: true },
    };
    const shown: Array<{ title: string }> = [];
    const sounds: string[] = [];
    let currentNow = Date.parse(T0);

    const stop = startThreadNotifications({
      kit: {
        ...v1Notifications,
        mode: () => "notifications-and-sound",
        subscribe: () => () => {},
        playSound: async (kind) => {
          sounds.push(kind);
        },
      },
      source: {
        getSnapshot: () => snapshot,
        subscribe: (l) => {
          listeners.add(l);
          return () => listeners.delete(l);
        },
      },
      env: {
        now: () => currentNow,
        focused: () => false,
        windows: () => false,
        permission: () => "granted",
        show: (title) => {
          shown.push({ title });
          return { close: () => {} };
        },
        reveal: () => {},
        onFocus: () => () => {},
      },
      threadAlerts: () => "needs_you_and_results",
      botAlerts: () => "needs_you_and_results",
      soundPresets: () => ({ completed: "chime", needsInput: "bell" }),
      hostNotifications: () => ({
        turnCompleteMode: "long_only",
        phoneOnlyWhenAway: true,
        awayAfterSecs: 60,
        heldEscalationSecs: 30,
        muteExemptNeedsYou: true,
      }),
      openThreadIds: () => [],
      inboxFocused: () => false,
      open: () => {},
      announce: () => {},
    });

    const push = (...cards: ThreadCard[]) => {
      const next = { ...snapshot.state.cards };
      for (const c of cards) next[c.id] = c;
      snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
      for (const l of listeners) l();
    };

    // Short run (30s) is suppressed under long_only.
    push(card("short-1", { status: "running" }), card("long-1", { status: "running" }));
    currentNow += 30_000;
    push(card("short-1", { status: "idle", latestRunCompletedAt: new Date(currentNow).toISOString(), latestRunOutcome: "completed" }));
    expect(shown).toHaveLength(0);
    expect(sounds).toEqual([]);

    // Long run (65s) notifies with banner and sound.
    currentNow += 35_000;
    push(card("long-1", { status: "idle", latestRunCompletedAt: new Date(currentNow).toISOString(), latestRunOutcome: "completed" }));
    expect(shown).toHaveLength(1);
    expect(sounds).toEqual(["completion"]);
    stop();
  });
});
