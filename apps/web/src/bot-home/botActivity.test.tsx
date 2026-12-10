// @vitest-environment jsdom
// The bot's Activity in four buckets (owner 2026-12-10): Needs you, Running, Slack, Done. Slack conversations the host opens
// for a Slack DM or thread list under Slack & channels and never in the bot's own Tasks.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { ThreadCard } from "../host/wire.ts";
import { BotActivityBuckets } from "./BotActivityBuckets.tsx";
import { botActivityCounts, isSlackConversation, splitBotActivity } from "./botActivity.ts";
import { makeBotCard } from "./botChatTestHarness.tsx";

const card = (id: string, patch: Record<string, unknown> = {}): ThreadCard =>
  makeBotCard(id, { kind: "worker", botId: null, title: id, parent: { threadId: "t-bot" }, status: "done", ...patch } as unknown as Partial<ThreadCard>);
const slack = (id: string, patch: Record<string, unknown> = {}) => card("thr_slack_" + id, { kind: "bot", ...patch });

describe("botActivity", () => {
  it("knows a Slack conversation by the host's thread id and kind, never by its title", () => {
    expect(isSlackConversation(slack("ab12"))).toBe(true);
    expect(isSlackConversation(slack("unlinked_ab12"))).toBe(true);
    expect(isSlackConversation(card("thr_slack_x", { kind: "worker" }))).toBe(false);
    expect(isSlackConversation(card("t-1", { kind: "bot", title: "Slack: hi" }))).toBe(false);
  });

  it("puts Slack conversations under Slack & channels and the rest under Tasks, keeping their order", () => {
    const workers = [card("t-1"), slack("a"), card("t-2"), slack("b")];
    const split = splitBotActivity(workers);
    expect(split.tasks.map((c) => c.id)).toEqual(["t-1", "t-2"]);
    expect(split.channels.map((c) => c.id)).toEqual(["thr_slack_a", "thr_slack_b"]);
  });

  it("counts the four buckets: a failed thread needs the person, a live Slack conversation counts under Slack", () => {
    const counts = botActivityCounts([
      card("ask", { status: "needs_you" }),
      card("broke", { status: "failed" }),
      card("run", { status: "running", activeRunId: "r1" }),
      card("ok"),
      slack("live", { status: "running", activeRunId: "r2" }),
      slack("quiet"),
    ]);
    expect(counts).toEqual({ needsYou: 2, running: 1, slack: 1, done: 2 });
  });
});

describe("BotActivityBuckets", () => {
  let host: HTMLDivElement;
  beforeEach(async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("en");
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.createElement("div");
    document.body.append(host);
  });
  afterEach(() => {
    host.remove();
    act(() => setWebLocaleForTest("en"));
  });

  it("shows four labelled counts, Slack with its logo, and marks a waiting Needs you", () => {
    const root = createRoot(host);
    act(() => root.render(createElement(BotActivityBuckets, { counts: { needsYou: 1, running: 0, slack: 2, done: 3 } })));
    const items = [...host.querySelectorAll<HTMLElement>("[data-bot-activity-bucket]")];
    expect(items.map((i) => i.textContent)).toEqual(["Needs you1", "Running0", "Slack2", "Done3"]);
    expect(items[0]?.dataset.attention).toBe("true");
    expect(items[1]?.dataset.empty).toBe("true");
    expect(items[2]?.querySelector("[data-slack-logo]")).not.toBeNull();
    expect(host.querySelector("[data-bot-activity-buckets]")?.getAttribute("aria-label")).toBe("Activity summary");
    act(() => setWebLocaleForTest("ko"));
    expect(host.querySelector("[data-bot-activity-bucket='needs_you']")?.textContent).toBe("확인 필요1");
    act(() => root.unmount());
  });
});
