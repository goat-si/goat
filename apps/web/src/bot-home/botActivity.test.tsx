// @vitest-environment jsdom
// The bot's Activity in four buckets (owner 2026-12-10): Needs you, Running, Slack, Done. Slack conversations the host opens
// for a Slack DM or thread list under Slack & channels and never in the bot's own Tasks.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { ThreadCard } from "../host/wire.ts";
import { BotActivityBuckets } from "../slot-features/bot-inspector/BotActivityBuckets.tsx";
import { botActivityCounts, filterArchivedLedgerRows, isSlackConversation, liveBotWorkRows, splitBotActivity } from "./botActivity.ts";
import { makeBotCard } from "./botChatTestHarness.tsx";

const card = (id: string, patch: Record<string, unknown> = {}): ThreadCard =>
  makeBotCard(id, { kind: "worker", botId: null, title: id, parent: { threadId: "t-bot" }, status: "done", ...patch } as unknown as Partial<ThreadCard>);
const slack = (id: string, patch: Record<string, unknown> = {}) => card("thr_slack_" + id, { kind: "bot", ...patch });

describe("botActivity", () => {
  it("hides local archived ledger twins even when named, but retains missing remote work and the queue", () => {
    const since = "2026-12-10T00:00:00Z";
    const rows = [
      { workKey: "local", threadId: "t-1", title: "local", state: "working" as const, machine: "Local", since },
      { workKey: "remote", threadId: "t-1", title: "remote", state: "working" as const, machine: "Remote", since },
      { workKey: "queued", title: "queued", state: "queued" as const, since },
    ];
    const visible = filterArchivedLedgerRows(rows, [card("t-1", { archivedAt: since })], "Local");
    expect(visible.map((row) => row.workKey)).toEqual(["remote", "queued"]);
    expect(botActivityCounts([], visible).running).toBe(2);
    const cards = { "t-1": card("t-1", { archivedAt: since }) };
    expect(liveBotWorkRows(rows, cards, "Local")?.map((row) => row.workKey)).toEqual(["remote", "queued"]);
    expect(liveBotWorkRows(rows, cards)?.map((row) => row.workKey)).toEqual(["local", "remote", "queued"]);
  });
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

  it("counts each piece of work in one bucket: failed or waiting Slack work is Needs you, live Slack work is Slack", () => {
    const counts = botActivityCounts([
      card("ask", { status: "needs_you" }),
      card("broke", { status: "failed" }),
      card("run", { status: "running", activeRunId: "r1" }),
      card("ok"),
      slack("live", { status: "running", activeRunId: "r2" }),
      slack("asks", { status: "needs_you" }),
      slack("quiet"),
    ]);
    expect(counts).toEqual({ needsYou: 3, running: 1, slack: 1, done: 2 });
    expect(counts.needsYou + counts.running + counts.slack + counts.done).toBe(7);
  });

  it("reads the work ledger as the Tasks list does: a running card it says waits for you, and queued work with no card", () => {
    const since = "2026-12-10T00:00:00Z";
    const counts = botActivityCounts(
      [card("run", { status: "running", activeRunId: "r1" }), card("wait", { status: "running", activeRunId: "r2" })],
      [
        { workKey: "wait", threadId: "wait", title: "Wait", state: "waiting_for_you", since },
        { workKey: "later", title: "Write the changelog", state: "queued", since },
        { workKey: "gone", title: "Old", state: "done", since },
      ],
    );
    expect(counts).toEqual({ needsYou: 1, running: 2, slack: 0, done: 0 });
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
