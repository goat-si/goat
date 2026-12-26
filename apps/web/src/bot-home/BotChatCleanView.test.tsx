// @vitest-environment jsdom
// Owner 2026-12-06 (Bot Chat screenshot): the web bot chat shows neither what other threads sent the bot ("Sent from
// another thread" bubbles holding <remote_reports> or a child's report) nor the turn's "Recalled N memories" bar.
// A coding thread keeps both. Driven through the real BotChat / ThreadColumn and the lifted v1 timeline.
import { act, createElement } from "react";
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { writeFoldLongBotAnswers } from "../ui-state/botAnswerFold.ts";

// jsdom has no layout, so the virtualized list draws every row (as BotChatPolish.test.tsx does).
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly className?: string;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    const { createElement: h, Fragment, useLayoutEffect } = require("react");
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: () => {}, scrollToIndex: () => {}, scrollToOffset: () => {}, getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h("div", { className: props.className, "data-mock-legend-list": "" },
      props.data.map((item, index) => h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index }))),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null));
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId, type BotChatTestTransport } from "./botChatTestHarness.tsx";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-clean";
let teardown: Array<() => void> = [];

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

const at = (seq: number) => new Date(Date.UTC(2026, 11, 6, 0, 0, seq)).toISOString();

/** Emits the lines after the card's applied seq (1), as a live host would. */
function emitLines(transport: BotChatTestTransport, threadId: string, lines: LogLine[]) {
  const subId = threadSubId(transport);
  const shifted = lines.map((line) => ({ ...line, seq: line.seq + 1 }));
  for (const line of shifted) transport.emit({ type: "thread_event", subId, threadId, line });
  transport.emit({ type: "thread_caught_up", subId, threadId, cursor: { epoch: "e1", seq: shifted.at(-1)?.seq ?? 0 } });
}

const accepted = (seq: number, inputId: string, text: string, from: { kind: "user" } | { kind: "child"; threadId: string } | { kind: "system" } = { kind: "user" }) =>
  makeLine(seq, at(seq), { type: "input.accepted", inputId, from, mode: "followup", text, clientRequestId: "c-" + inputId } as never);
const started = (seq: number, runId: string, inputIds: string[]) =>
  makeLine(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null } as never);
const finished = (seq: number, runId: string) => makeLine(seq, at(seq), { type: "run.finished", runId, outcome: "completed" } as never);
const answer = (seq: number, runId: string, id: string, text: string) =>
  makeLine(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: makeItem(THREAD, runId, id, at(seq), { type: "assistant_message", messageId: id, text, streaming: false }) } as never);

const REMOTE_REPORTS = "<remote_reports>\n\nReports from threads this thread launched, delivered since your last turn.\n\n> Lane B finished: 12 tests pass.\n\n</remote_reports>";

describe("web bot chat leaves out what other threads sent the bot", () => {
  it("draws no bubble for a child's <remote_reports> wake or an agent's cross-thread send, and keeps the person's message and the bot's reply", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    act(() => emitLines(transport, THREAD, [
      accepted(1, "i1", "Ship the release when lanes finish."),
      started(2, "r1", ["i1"]),
      answer(3, "r1", "a1", "On it."),
      finished(4, "r1"),
      accepted(5, "i2", REMOTE_REPORTS, { kind: "child", threadId: "t-lane-b" }),
      started(6, "r2", ["i2"]),
      makeLine(7, at(7), { type: "item.completed", runId: "r2", engineLocator: null, item: makeItem(THREAD, "r2", "u-agent", at(7), {
        type: "user_message", messageId: "m-agent", text: "Lane C says the build is green.", createdBy: "agent", senderThreadId: "t-lane-c",
        creationSource: "mcp", inputIntent: "turn_start", attachments: [] }) } as never),
      answer(8, "r2", "a2", "Both lanes are green; releasing now."),
      finished(9, "r2"),
    ]));
    await flush();
    const text = mounted.host.textContent ?? "";
    expect(text).toContain("Ship the release when lanes finish.");
    expect(text).toContain("Both lanes are green; releasing now.");
    expect(text).not.toContain("remote_reports");
    expect(text).not.toContain("Lane B finished");
    expect(text).not.toContain("Lane C says the build is green.");
    expect(text).not.toContain("Sent from another thread");
    expect(mounted.host.querySelector('[data-user-message-attribution="agent"]')).toBeNull();
  });
});

const memoryRun = (threadId: string): LogLine[] => [
  accepted(1, "i1", "What did we decide about deploys?"),
  started(2, "r1", ["i1"]),
  makeLine(3, at(3), { type: "item.completed", runId: "r1", engineLocator: null, item: makeItem(threadId, "r1", "mem-1", at(3), {
    type: "dynamic_tool", toolName: "memory_search", input: { query: "deploy policy" }, output: null }) } as never),
];

describe("web bot chat leaves out the turn memory bar", () => {
  it("shows no Recalled N memories row in the bot chat", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    act(() => emitLines(transport, THREAD, memoryRun(THREAD)));
    await flush();
    expect(mounted.host.textContent).toContain("What did we decide about deploys?");
    expect(mounted.host.querySelector("[data-bot-calm-timeline]")).not.toBeNull();
    expect(mounted.host.querySelector("[data-turn-memory]")).toBeNull();
    expect(mounted.host.textContent).not.toContain("Recalled");
    // No receipt is asked for a bar the bot chat never shows.
    expect(JSON.stringify(transport.sent)).not.toContain("memory_turn_receipt");
  });

  it("still shows it in a coding thread", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard("t-coding", { kind: "thread", botId: null } as never);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(ThreadColumn, { card, onStarted: vi.fn() } as never));
    teardown.push(mounted.unmount);
    await flush();
    act(() => emitLines(transport, "t-coding", memoryRun("t-coding")));
    await flush();
    expect(mounted.host.textContent).toContain("What did we decide about deploys?");
    expect(mounted.host.querySelector('[data-turn-memory="recalled"]')?.textContent).toContain("Recalled 1 memory");
  });
});

const toolRun = (threadId: string): LogLine[] => [
  accepted(1, "i1", "Is the build green?"),
  started(2, "r1", ["i1"]),
  makeLine(3, at(3), { type: "item.completed", runId: "r1", engineLocator: null, item: makeItem(threadId, "r1", "cmd-1", at(3), {
    type: "command_execution", input: "pnpm test --filter raw-tool-call", exitCode: 0, output: "ok" }) } as never),
  makeLine(4, at(4), { type: "item.completed", runId: "r1", engineLocator: null, item: makeItem(threadId, "r1", "a1", at(4), {
    type: "assistant_message", messageId: "a1", text: "Yes, the build is green.", streaming: false }) } as never),
  finished(5, "r1"),
];

describe("a bot conversation beside the bot chat (Split) reads as the bot chat (owner 2026-12-10)", () => {
  const SLACK = "thr_slack_ab12";
  it("shows the question and the answer of a Slack conversation, never its tool rows", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(SLACK, { title: "Slack: build?", parent: { threadId: THREAD, byItemId: "slack-ab12" } } as never);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(ThreadColumn, { card, onStarted: vi.fn(), splitPane: true } as never));
    teardown.push(mounted.unmount);
    await flush();
    act(() => emitLines(transport, SLACK, toolRun(SLACK)));
    await flush();
    const text = mounted.host.textContent ?? "";
    expect(text).toContain("Is the build green?");
    expect(text).toContain("Yes, the build is green.");
    expect(text).not.toContain("raw-tool-call");
    // A thread view folds the finished turn's work behind "Worked for ..."; the bot chat has no such row.
    expect(text).not.toContain("Worked for");
  });

  it("keeps the full trace in the thread view (the pane's Full button) and for a person's thread in Split", async () => {
    for (const [card, splitPane] of [
      [makeBotCard(SLACK, { title: "Slack: build?" }), false],
      [makeBotCard("t-coding", { kind: "thread", botId: null } as never), true],
    ] as const) {
      teardown.push(installTimelineDomShims());
      const { transport, client } = connectedClient(card);
      const mounted = mountWithHost(client, createElement(ThreadColumn, { card, onStarted: vi.fn(), splitPane } as never));
      await flush();
      act(() => emitLines(transport, card.id, toolRun(card.id)));
      await flush();
      expect(mounted.host.textContent).toContain("Yes, the build is green.");
      expect(mounted.host.textContent).toContain("Worked for");
      mounted.unmount();
    }
  });
});


describe("web bot chat Show more / Show less (owner 2026-12-06 polish)", () => {
  // Long answers fold by default (owner 2026-12-09): nothing is set before a test, and the device choice is reset after.
  afterEach(() => { window.localStorage.clear(); });
  it("folds a long answer behind Show more by default and shows it whole once the setting is turned off", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    const longText = Array.from({ length: 16 }, (_, i) => `Line ${i + 1}: the release lane finished its checks.`).join("\n");
    act(() => emitLines(transport, THREAD, [answer(1, "r1", "msg-long", longText)]));
    await flush();
    const row = mounted.host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="msg-long"]')!;
    expect(row.querySelector<HTMLElement>("[data-thread-find-text]")!.dataset.botFolded).toBe("true");
    expect(row.querySelector("button[data-bot-fold-toggle]")?.textContent).toBe("Show more");

    act(() => { writeFoldLongBotAnswers(false); });
    await flush();
    expect(row.querySelector<HTMLElement>("[data-thread-find-text]")!.dataset.botFolded).toBeUndefined();
    expect(row.querySelector("button[data-bot-fold-toggle]")).toBeNull();
    expect(row.textContent).toContain("Line 16: the release lane finished its checks.");
  });

  it("is a borderless ghost toggle with a 12px chevron tucked on the bubble's bottom edge, keeping aria-expanded", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD);
    const { transport, client } = connectedClient(card);
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    const longText = Array.from({ length: 16 }, (_, i) => `Line ${i + 1}: the release lane finished its checks.`).join("\n");
    act(() => emitLines(transport, THREAD, [answer(1, "r1", "msg-long", longText)]));
    await flush();
    const row = mounted.host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="msg-long"]')!;
    const bubble = row.querySelector<HTMLElement>("[data-thread-find-text]")!;
    const slot = bubble.nextElementSibling as HTMLElement;
    expect(slot.dataset.botSlot).toBe("fold");
    const toggle = slot.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]")!;
    expect(toggle.dataset.variant).toBe("ghost");
    expect(toggle.classList.contains("bot-fold-toggle")).toBe(true);
    const chevron = toggle.querySelector<SVGElement>('.bot-fold-chevron svg[data-bot-icon="chevron-down"]')!;
    expect(chevron.getAttribute("width")).toBe("12");
    expect(chevron.getAttribute("aria-hidden")).toBe("true");
    expect(toggle.textContent).toBe("Show more");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle.click());
    await flush();
    const open = row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]")!;
    expect(open.textContent).toBe("Show less");
    expect(open.getAttribute("aria-expanded")).toBe("true");
    expect(bubble.dataset.botFoldable).toBe("true");
  });

  it("styles it inside the bubble: reserved foot, pulled-up slot, borderless pill, turning chevron, reduced motion", () => {
    const css = readFileSync(path.join(import.meta.dirname, "botChatPolish.css"), "utf8");
    const rule = (selector: string) => {
      const at = css.indexOf(selector + " {");
      if (at < 0) throw new Error("no rule " + selector);
      return css.slice(at, css.indexOf("}", at));
    };
    expect(rule('> [data-thread-find-text][data-bot-foldable="true"]')).toContain("padding-bottom: 34px");
    expect(rule('[data-bot-polish] [data-bot-slot="fold"]')).toContain("margin-top: -32px");
    const toggle = rule("[data-bot-polish] .bot-polish-button.bot-fold-toggle");
    expect(toggle).toContain("border-radius: 9999px");
    expect(toggle).not.toContain("border-color: var(--goat2-border-strong");
    expect(rule("[data-bot-polish] .bot-polish-button.bot-fold-toggle:hover")).toContain("border-color: transparent");
    expect(rule(".bot-fold-chevron")).toContain("transition: transform 120ms ease-out");
    expect(rule('.bot-fold-toggle[aria-expanded="true"] .bot-fold-chevron')).toContain("rotate(180deg)");
    expect(css).toMatch(/prefers-reduced-motion: reduce\) \{[^}]*\.bot-fold-chevron/s);
    // The answer has no surface of its own, so the fade is the canvas token (both themes), solid under the toggle.
    expect(rule('[data-message-role="assistant"] > :not([data-bot-slot]) > [data-thread-find-text]')).not.toMatch(/background|border:|border-radius|padding/);
    expect(rule('[data-thread-find-text][data-bot-folded="true"]::after')).toContain("inset 0 -34px 0 0 var(--surface-well)");
  });
});


it("keeps the human-readable decision answer and hides cross-thread updates and repeated watchdog notices in Bot chat", async () => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  const silentDeath = '[GOAT watchdog: SILENT_DEATH] Your worker for "[bot-sprint-fleet-hub]" (thr_a749) stopped at 19:10 without reporting a result.';
  act(() => emitLines(transport, THREAD, [
    accepted(1, "a", "Decision answered: Layout\nDecision id: pending:t:ask_1\nAnswer:\n- Layout: Single line\n- Scope: Mobile too\nAnswered by: the person", { kind: "system" }),
    started(2, "r1", ["a"]),
    finished(3, "r1"),
    accepted(4, "b", "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\n<goat_skill name=\"x\">hidden</goat_skill>", { kind: "system" }),
    started(5, "r2", ["b"]),
    finished(6, "r2"),
    { ...accepted(7, "c", "internal update"), createdBy: "agent", senderThreadId: "peer" } as LogLine,
    started(8, "r3", ["c"]),
    finished(9, "r3"),
    accepted(10, "w1", silentDeath, { kind: "system" }),
    accepted(11, "w2", silentDeath, { kind: "system" }),
    started(12, "r4", ["w1", "w2"]),
    answer(13, "r4", "a4", "Wave 1 is running cleanly."),
    finished(14, "r4"),
  ]));
  await flush();
  const text = mounted.host.textContent ?? "";
  expect(text).toContain("Answered · Layout: Single line · Scope: Mobile too");
  expect(text).toContain("Wave 1 is running cleanly.");
  expect(text).not.toContain("Update from another thread");
  expect(text).not.toContain("GOAT watchdog");
  expect(text).not.toContain("SILENT_DEATH");
  expect(text).not.toMatch(/Decision (id|answered)|Answered by|GOAT:|goat_skill|internal update/);
});

// The bot is told about it in a message of its own, which used to replace the line by "Question closed".
it.each([
  [{ outcome: "expired", text: "expired unanswered" }, "Decision expired", "Expired"],
  [{ outcome: "withdrawn" }, "Decision withdrawn", "Withdrawn"],
  [{ outcome: "cancel" }, "Decision withdrawn", "Dismissed"],
  [{ outcome: "cancel", text: "The host restarted before this request was answered." }, "Decision withdrawn", "Question closed"],
  // The host tells the bot this one as an answer.
  [{ outcome: "decline" }, "Decision answered", "Declined"],
  [{ outcome: "from_the_future" }, "Decision withdrawn", "Question closed"],
])("says in Bot chat how a question ended without an answer: %j", async (resolved, told, words) => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  const asked = [
    makeLine(1, at(1), { type: "request.opened", requestId: "ask_1", runId: null, itemId: null, kind: "question", origin: "agent", summary: "Which channel?" } as never),
    makeLine(2, at(2), { type: "request.resolved", requestId: "ask_1", ...resolved } as never),
  ];
  act(() => emitLines(transport, THREAD, asked));
  await flush();
  expect(mounted.host.textContent).toContain("Asked: Which channel? · " + words);
  act(() => emitLines(transport, THREAD, [
    ...asked,
    { ...accepted(3, "a", told + ": Which channel?\nDecision id: pending:t:ask_1\n" + (told === "Decision answered" ? "Answer: decline\nAnswered by: the person" : "A withdrawn item means no."), { kind: "system" }), clientRequestId: "answer:ask_1" } as LogLine,
    started(4, "r1", ["a"]),
    answer(5, "r1", "a1", "Then I stop here."),
    finished(6, "r1"),
  ]));
  await flush();
  const text = mounted.host.textContent ?? "";
  expect(text).toContain("Then I stop here.");
  expect(text.split("Asked: Which channel? · " + words)).toHaveLength(2);
  if (words !== "Question closed") expect(text).not.toContain("Question closed");
  expect(text).not.toMatch(/Decision (id|expired|withdrawn|answered)|Answered/);
});

/** What the bot is told about a request, in the words of the host (delivery_text in goat2-host-ports bot/asks.rs). */
const told = (seq: number, requestId: string, title: string, words: string) => {
  const ended = /^(?:expired|withdrawn)$/.exec(words);
  const rest = ended ? "\nAn " + words + " item means no." : "\nAnswer: " + words + "\nAnswered by: the person";
  return { ...accepted(seq, "told-" + requestId, "Decision " + (ended ? words : "answered") + ": " + title + "\nDecision id: pending:t:" + requestId + rest, { kind: "system" }), clientRequestId: "answer:" + requestId } as LogLine;
};
async function botChatOf(lines: LogLine[]) {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  act(() => emitLines(transport, THREAD, lines));
  await flush();
  return mounted.host.textContent ?? "";
}

// It used to be replaced by "Answered · accept" or "Answered · decline".
it.each([["accept", "Approved"], ["acceptForSession", "Approved for this session"], ["decline", "Declined"]])("keeps the line of an agent's own approval in Bot chat: %s", async (outcome, words) => {
  const text = await botChatOf([
    makeLine(1, at(1), { type: "request.opened", requestId: "ask_2", runId: null, itemId: null, kind: "approval", origin: "agent", summary: "Ship the canary?" } as never),
    makeLine(2, at(2), { type: "request.resolved", requestId: "ask_2", outcome } as never),
    told(3, "ask_2", "Ship the canary?", outcome.toLowerCase()),
    started(4, "r1", ["told-ask_2"]),
    answer(5, "r1", "a1", "I go on."),
    finished(6, "r1"),
  ]);
  expect(text).toContain("I go on.");
  expect(text.split("Approval request: Ship the canary? · " + words)).toHaveLength(2);
  expect(text).not.toContain("Answered");
});

it("keeps the reason of an agent marked in Bot chat, as in the thread", async () => {
  const text = await botChatOf([
    makeLine(1, at(1), { type: "request.opened", requestId: "ask_5", runId: null, itemId: null, kind: "question", origin: "agent", summary: "Which channel?" } as never),
    makeLine(2, at(2), { type: "request.resolved", requestId: "ask_5", outcome: "answered", answers: { channel: "Canary" }, text: "Canary\n- note: Both are free", answeredBy: "agent:thr_parent" } as never),
    { ...told(3, "ask_5", "Which channel?", ""), text: "Decision answered: Which channel?\nDecision id: pending:t:ask_5\nAnswer: Canary\n- note: Both are free\nAnswered by: agent:thr_parent" } as LogLine,
    started(4, "r1", ["told-ask_5"]),
    answer(5, "r1", "a1", "I go on."),
    finished(6, "r1"),
  ]);
  expect(text).toContain("Answered · Canary · Note: Both are free");
});

it("keeps an answer that is the word decline, in Bot chat", async () => {
  const text = await botChatOf([
    makeLine(1, at(1), { type: "request.opened", requestId: "ask_4", runId: null, itemId: null, kind: "question", origin: "agent", summary: "Accept or decline the offer?" } as never),
    makeLine(2, at(2), { type: "request.resolved", requestId: "ask_4", outcome: "answered", text: "decline" } as never),
    told(3, "ask_4", "Accept or decline the offer?", "decline"),
    started(4, "r1", ["told-ask_4"]),
    answer(5, "r1", "a1", "I go on."),
    finished(6, "r1"),
  ]);
  expect(text).toContain("Answered · decline");
  expect(text).not.toContain("Question closed");
});

// The page starts after the question. The host writes how it ended and what the bot is told together. Neither says whether it
// was a question: an approval or a secret of the bot ends in the same words.
it.each([
  ["declined", { outcome: "decline" }, "decline", "Request closed"],
  ["declined with a reason", { outcome: "decline", text: "Too early" }, "Too early", "Request closed"],
  ["declined, and the page starts after that too", null, "decline", "Request closed"],
  ["withdrawn", { outcome: "cancel" }, "withdrawn", "Request closed"],
  ["expired, and the page starts after that too", null, "expired", "Request closed"],
  ["answered with that very word", { outcome: "answered", text: "decline" }, "decline", "Answered · decline"],
  ["answered", { outcome: "answered", text: "Canary" }, "Canary", "Answered · Canary"],
])("says in Bot chat how a question ended that is not loaded: %s", async (_name, resolved, words, shown) => {
  const text = await botChatOf([
    ...(resolved ? [makeLine(2, at(2), { type: "request.resolved", requestId: "ask_3", ...resolved } as never)] : []),
    told(3, "ask_3", "Which channel?", words),
    started(4, "r1", ["told-ask_3"]),
    answer(5, "r1", "a1", "I go on."),
    finished(6, "r1"),
  ]);
  expect(text).toContain("I go on.");
  expect(text).toContain(shown);
  if (shown === "Request closed") expect(text).not.toMatch(/Answered|Too early/);
});

// The page starts after the host's own message too, so only the engine's copy of it is there. It names no request.
it.each([["decline", "Request closed"], ["Canary", "Answered · Canary"]])("says in Bot chat how a question ended when only the engine's copy is loaded: %s", async (words, shown) => {
  const { text, clientRequestId: _id } = told(1, "ask_6", "Which channel?", words) as unknown as { readonly text: string; readonly clientRequestId: string };
  const chat = await botChatOf([
    started(1, "r1", []),
    makeLine(2, at(2), { type: "item.completed", runId: "r1", engineLocator: null, item: makeItem(THREAD, "r1", "u-told", at(2), {
      type: "user_message", messageId: "m-told", text, createdBy: "system", creationSource: "provider", inputIntent: "turn_start", attachments: [] }) } as never),
    answer(3, "r1", "a1", "I go on."),
    finished(4, "r1"),
  ]);
  expect(chat).toContain("I go on.");
  expect(chat).toContain(shown);
  if (words === "decline") expect(chat).not.toContain("Answered");
});

// Here the opening line names the kind, and how it ended is not there yet.
it.each([["question", "Question closed"], ["decision", "Question closed"], ["approval", "Request closed"], ["secret", "Request closed"]])("names a loaded %s in Bot chat when it ended", async (kind, shown) => {
  const text = await botChatOf([
    makeLine(1, at(1), { type: "request.opened", requestId: "ask_7", runId: null, itemId: null, kind, origin: "agent", summary: "Ship the canary?" } as never),
    told(2, "ask_7", "Ship the canary?", "expired"),
    started(3, "r1", ["told-ask_7"]),
    answer(4, "r1", "a1", "I go on."),
    finished(5, "r1"),
  ]);
  expect(text).toContain(shown);
});

it("suppresses NO_REPLY followed by leaked user/<USER_REQUEST>/<ADDITIONAL_METADATA> watchdog echo and strips trailing leaked XML blocks from real replies", async () => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  const leakedNoReply = [
    "NO_REPLY",
    "user",
    "<USER_REQUEST>",
    '[GOAT watchdog: SILENT_DEATH] Your worker for "[bot-ui-mobilecleanchat] mobile bot chat: stop rendering cross-thread/watchdog notices as user bubbles [$cxc-loop $dev-design]" (thr_8a38661962a6b9fe1dbd9a6a321e23f9) stopped at 2026-12-18T10:36:11Z without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.',
    "Silent worker recap (thr_8a38661962a6b9fe1dbd9a6a321e23f9, completed silently): 5 command(s) (0 failed), 0 file edit(s), 4 other tool call(s).",
    "</USER_REQUEST>",
    "<ADDITIONAL_METADATA>",
    "The current local time is: 2026-12-18T19:38:44+09:00.",
    "</ADDITIONAL_METADATA>",
  ].join("\n");
  const replyWithTrailingLeak = [
    "빌드 확인 완료했습니다.",
    "user",
    "<USER_REQUEST>",
    "[GOAT watchdog: STALLED] internal prompt echo",
    "</USER_REQUEST>",
    "<ADDITIONAL_METADATA>",
    "The current local time is: 2026-12-18T19:39:00+09:00.",
    "</ADDITIONAL_METADATA>",
  ].join("\n");
  act(() => emitLines(transport, THREAD, [
    accepted(1, "u1", "진행 상황 알려줘"),
    started(2, "r1", ["u1"]),
    answer(3, "r1", "a-leak", leakedNoReply),
    answer(4, "r1", "a-ok", replyWithTrailingLeak),
    finished(5, "r1"),
  ]));
  await flush();
  const text = mounted.host.textContent ?? "";
  expect(text).toContain("진행 상황 알려줘");
  expect(text).toContain("빌드 확인 완료했습니다.");
  expect(text).not.toContain("NO_REPLY");
  expect(text).not.toContain("<USER_REQUEST>");
  expect(text).not.toContain("<ADDITIONAL_METADATA>");
  expect(text).not.toContain("SILENT_DEATH");
  expect(text).not.toContain("Silent worker recap");
  expect(mounted.host.querySelector('[data-message-id="a-leak"]')).toBeNull();
});

it("keeps full-width bubble actions on a valid sibling CSS selector with zero nested :has()", () => {
  const css = readFileSync(path.join(import.meta.dirname, "botChatPolish.css"), "utf8");
  expect(css).not.toMatch(/:has\([^)]*:has\(/);
  expect(css).toContain('~ [data-bot-slot="actions"]');
  expect(css).toContain("@container goat2-markdown-pane (max-width: 520px)");
});

it.each(["Inbox", "Bot chat"])("closes a runless bot ask answered through %s without sending a chat turn", async (surface) => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  const requestId = "ask_order";
  const item = makeItem(THREAD, "r1", "item_ask", at(1), {
    type: "user_input_request", requestId, questions: [{ id: "sort", header: "Order", question: "Which order?",
      options: [{ label: "Newest first", description: "Latest" }, { label: "Oldest first", description: "Earliest" }], allowCustomAnswer: true }],
  });
  const open = makeLine(2, at(2), { type: "request.opened", requestId, kind: "question", runId: null, itemId: item.id, origin: "agent", responseMode: "async", summary: "Which order?" });
  act(() => emitLines(transport, THREAD, [
    makeLine(1, at(1), { type: "item.completed", runId: "r1", engineLocator: null, item }), open,
  ]));
  await flush();
  const composer = () => mounted.host.querySelector("[data-goat2-composer]")!;
  expect(composer().textContent).toContain("Newest first");
  if (surface === "Bot chat") {
    const press = (label: string) => {
      const target = [...composer().querySelectorAll("button")].find((el) => el.textContent?.includes(label) || el.getAttribute("aria-label") === label);
      expect(target, label).toBeDefined();
      act(() => target!.click());
    };
    press("Newest first");
    await flush();
    press("Submit answer");
    await flush();
    expect(transport.sent.filter((f) => f.type === "resolve_request")).toMatchObject([
      { threadId: THREAD, requestId, outcome: "answered", answers: { sort: "Newest first" } },
    ]);
  }
  const resolve = (seq: number) => makeLine(seq, at(seq), { type: "request.resolved", requestId, outcome: "answered", answers: { sort: "Newest first" } } as never);
  act(() => emitLines(transport, THREAD, [resolve(3)]));
  await flush();
  expect(composer().textContent).not.toContain("Oldest first");
  expect(transport.sent.filter((frame) => frame.type === "resolve_request")).toHaveLength(surface === "Inbox" ? 0 : 1);
  expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
});

it("leaves a person's pasted tools preamble in their own Bot message", async () => {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, <BotChat bot={botRow(card)} onOpenTask={vi.fn()} />);
  teardown.push(mounted.unmount);
  await flush();
  const text = "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\nExplain this preamble.";
  act(() => emitLines(transport, THREAD, [accepted(1, "paste", text), started(2, "run", ["paste"])]));
  await flush();
  expect(mounted.host.querySelector('[data-message-role="user"]')?.textContent).toContain("Explain this preamble.");
  expect(mounted.host.textContent).not.toContain("Update from another thread");
});
