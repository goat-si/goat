// P1-15: a bot that already waits on one question and asks another alerts again (out of view), once per question, and an
// answered question alerts nobody. The bot's chat on screen stays silent: its dock marks the new request itself.
import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { v1Notifications } from "../notifications.ts";
import { startThreadNotifications } from "./coordinator.ts";

const T = "2026-12-24T00:00:00.000Z";
const asking = (openAsks: number, summary: string): ThreadCard => ({
  ...blankCard("bot", "bot", "Builder", T, { botId: "builder", parent: null, model: "m", cwd: "~" }),
  status: "needs_you",
  openAsks,
  needsYouAt: T,
  needsYou: { kind: "question", summary } as ThreadCard["needsYou"],
}) as ThreadCard;

function desk(viewing: boolean) {
  let cards: Record<string, ThreadCard> = {};
  const bots = { builder: { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile };
  const listeners = new Set<() => void>();
  const shown: Array<{ readonly title: string; readonly tag: string }> = [];
  const sounds: string[] = [];
  const stop = startThreadNotifications({
    kit: { ...v1Notifications, mode: () => "notifications-and-sound", playSound: async (kind) => { sounds.push(kind); } },
    source: {
      getSnapshot: () => ({ connection: "open", fromCache: false, state: { cards, bots, cardsCaughtUp: true } }),
      subscribe: (listener) => { listeners.add(listener); return () => listeners.delete(listener); },
    },
    env: {
      now: () => Date.parse(T),
      focused: () => viewing,
      windows: () => false,
      permission: () => "granted",
      show: (title, { tag }) => { shown.push({ title, tag }); return { close: () => {} }; },
      reveal: () => {},
      onFocus: () => () => {},
    },
    threadAlerts: () => "needs_you",
    botAlerts: () => "needs_you",
    soundPresets: () => ({ completed: "chime", needsInput: "bell" }),
    openThreadIds: () => (viewing ? ["bot"] : []),
    open: () => {},
    announce: () => {},
  });
  const push = (card: ThreadCard) => { cards = { ...cards, [card.id]: card }; for (const listener of listeners) listener(); };
  push({ ...asking(0, ""), status: "idle", needsYou: null, needsYouAt: null } as ThreadCard);
  return { shown, sounds, push, stop };
}

describe("a second question while the first is open", () => {
  it("alerts for each question when the chat is out of view", () => {
    const d = desk(false);
    d.push(asking(1, "Which region?"));
    d.push(asking(2, "Which version?"));
    expect(d.shown).toHaveLength(2);
    expect(new Set(d.shown.map((n) => n.tag)).size).toBe(2);
    d.push(asking(1, "Which version?"));
    expect(d.shown).toHaveLength(2);
    d.stop();
  });

  it("stays silent while the person looks at the chat", () => {
    const d = desk(true);
    d.push(asking(1, "Which region?"));
    d.push(asking(2, "Which version?"));
    expect(d.shown).toEqual([]);
    expect(d.sounds).toEqual([]);
    d.stop();
  });
});
