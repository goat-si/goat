import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { startThreadNotifications, type NotificationDismissal, type NotificationEnv } from "./coordinator.ts";
import { blankCard } from "../host/fakeHost.ts";
import { v1Notifications } from "../surfaces.ts";

// N-2: notification_dismissed from the host closes stale banners here and in the desktop main process.
const T0 = "2026-11-29T00:00:00.000Z";
const at = (minutes: number) => new Date(Date.parse(T0) + minutes * 60_000).toISOString();
let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, T0, { botId: null, parent: null, model: "m", cwd: "~" }),
  status: "idle",
  appliedSeq: ++written,
  ...patch,
});
type Dismissed = NotificationDismissal & { readonly type: string; readonly sequence: number; readonly requestId?: string };

function setup() {
  const listeners = new Set<() => void>();
  let dismissed: ((frame: Dismissed) => void) | null = null;
  let snapshot = { connection: "open", fromCache: false, state: { cards: {} as Record<string, ThreadCard>, bots: {}, cardsCaughtUp: true } };
  const shown: Array<{ title: string; threadId?: string | undefined; ask?: boolean | undefined; closed: boolean }> = [];
  const desktop: Array<[string, string]> = [];
  const env: NotificationEnv = {
    now: () => Date.parse(at(60)),
    focused: () => false,
    windows: () => false,
    permission: () => "granted",
    show: (title, options) => {
      const entry = { title, threadId: options.threadId, ask: options.ask, closed: false };
      shown.push(entry);
      return { close: () => (entry.closed = true) };
    },
    reveal: () => {},
    onFocus: () => () => {},
    dismiss: (threadId, kind) => desktop.push([threadId, kind]),
  };
  const stop = startThreadNotifications({
    kit: { ...v1Notifications, mode: () => "notifications", subscribe: () => () => {} },
    source: {
      getSnapshot: () => snapshot,
      subscribe: (l) => {
        listeners.add(l);
        return () => listeners.delete(l);
      },
      watchNotificationDismissed: (cb) => {
        dismissed = cb;
        return () => (dismissed = null);
      },
    },
    env,
    threadAlerts: () => "needs_you_and_results",
    botAlerts: () => "needs_you_and_results",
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
  const dismiss = (frame: Partial<Dismissed> & Pick<Dismissed, "threadId" | "reason" | "threadOpenAsks">) =>
    dismissed?.({ type: "notification_dismissed", sequence: 1, ...frame } as Dismissed);
  return { shown, desktop, push, dismiss, stop, watching: () => dismissed !== null };
}

describe("coordinator notification_dismissed", () => {
  it("closes reply and completion banners on a read, ask banners only once no ask is open", () => {
    const s = setup();
    s.push(card("a", { status: "running" }), card("b", { status: "running" }));
    s.push(card("a", { status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }));
    s.push(card("b", { status: "needs_you", openAsks: 2, needsYou: { kind: "approval", summary: "Ship?" } as ThreadCard["needsYou"] }));
    expect(s.shown.map((x) => [x.threadId, x.ask ?? false])).toEqual([
      ["a", false],
      ["b", true],
    ]);
    // A read of b leaves its ask banner; a read of a closes its completion banner.
    s.dismiss({ threadId: "b", reason: "thread_read", threadOpenAsks: 2 });
    expect(s.shown[1]?.closed).toBe(false);
    s.dismiss({ threadId: "a", reason: "thread_read", threadOpenAsks: 0 });
    expect(s.shown[0]?.closed).toBe(true);
    // One of b's two asks resolved elsewhere: its banner stays; the last one closes it.
    s.dismiss({ threadId: "b", reason: "request_resolved", requestId: "r1", threadOpenAsks: 1 });
    expect(s.shown[1]?.closed).toBe(false);
    s.dismiss({ threadId: "b", reason: "request_resolved", requestId: "r2", threadOpenAsks: 0 });
    expect(s.shown[1]?.closed).toBe(true);
    expect(s.desktop).toEqual([
      ["b", "other"],
      ["a", "other"],
      ["b", "ask"],
    ]);
    s.stop();
    expect(s.watching()).toBe(false);
  });
});
