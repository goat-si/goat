// Owner report 2026-12-07 (Grok Bot reference): in the Bot chat every follow-up carried a "Steer" chip, consecutive
// bubbles sat 40-90px apart, a short conversation hung from the top with an empty band above the composer, and on the
// OLED canvas the user bubble and the page were both near-black. The bot's answer has a bubble of its own (owner 2026-12-26). These tests measure what a person sees
// in the real Bot chat in Chromium; the coding-thread case shows the Steer marker stays where it means something.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { V1Boundary, V1ThreadTimeline } from "../surfaces.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 60_000 });

const THREAD = "t-bot-grok-rhythm";
const cleanup: Array<() => void> = [];
const wasDark = document.documentElement.classList.contains("dark");
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
  document.documentElement.classList.toggle("dark", wasDark);
});

const at = (s: number) => new Date(Date.UTC(2026, 11, 5, 3, 0, 0) + s * 1000).toISOString();
type Line = Record<string, unknown>;
const user = (seq: number, n: string, text: string): Line => ({ seq, at: at(seq), type: "input.accepted", inputId: "in-" + n, clientRequestId: "cr-" + n, from: { kind: "user" }, mode: "followup", text });
const started = (seq: number, run: string, inputIds: string[]): Line => ({ seq, at: at(seq), type: "run.started", runId: run, inputIds, generation: 1, engineRef: null });
const steered = (seq: number, run: string, n: string): Line => ({ seq, at: at(seq), type: "input.delivered", runId: run, inputId: "in-" + n, as: "steer", outcome: "accepted" });
const answer = (seq: number, run: string, id: string, text: string): Line => ({ seq, at: at(seq), type: "item.completed", runId: run, engineLocator: null, item: makeItem(THREAD, run, id, at(seq), { type: "assistant_message", messageId: id, text, streaming: false }) });
const finished = (seq: number, run: string): Line => ({ seq, at: at(seq), type: "run.finished", runId: run, outcome: "completed" });

/** The owner's screenshot as a log: a finished exchange, a question the bot answers mid-run, then two steers. */
function steeredConversation(): Line[] {
  return [
    user(1, "1", "How long did the last build take?"), started(2, "r-1", ["in-1"]),
    answer(3, "r-1", "m-1", "The last build took 80 minutes. Most of it was the Rust test shards."), finished(4, "r-1"),
    user(5, "2", "Compare it with the one before too"), started(6, "r-2", ["in-2"]),
    answer(7, "r-2", "m-2", "Still on it. So far I've run a few checks. I'll reply here when it's done."),
    user(8, "3", "Then raise the limit to 7 on the linux box"), steered(9, "r-2", "3"),
    user(10, "4", "and merge it"), steered(11, "r-2", "4"),
  ];
}

/** 24 finished exchanges, then the same live tail: long enough to scroll. */
function longConversation(): Line[] {
  const lines: Line[] = [];
  let seq = 1;
  for (let i = 0; i < 24; i++) {
    lines.push(user(seq++, "q" + i, "Question number " + i + " about the build"), started(seq++, "r-q" + i, ["in-q" + i]));
    lines.push(answer(seq++, "r-q" + i, "m-q" + i, "Answer " + i + ". The shards ran in parallel and the slowest one took most of the time."), finished(seq++, "r-q" + i));
  }
  lines.push(user(seq++, "last", "and merge it"), started(seq++, "r-last", ["in-last"]));
  return lines;
}

async function frames(n = 3) {
  for (let i = 0; i < n; i++) await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
}

async function mountBotChat(lines: Line[], theme: "dark" | "light" = "dark") {
  await page.viewport(1000, 760);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD, { status: "running" } as never);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { style: { width: "900px", height: "700px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  act(() => {
    for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } });
  });
  // The app's theme hook settles on mount; the theme under test goes on after it, as the person's setting would.
  document.documentElement.classList.toggle("dark", theme === "dark");
  return mounted.host;
}

const userRow = (host: HTMLElement, n: string) => host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="user"][data-message-id="req:cr-' + n + '"]');
const userBubble = (host: HTMLElement, n: string) => userRow(host, n)?.querySelector<HTMLElement>(":scope > .group > [data-user-message-bubble]") ?? null;
const botBubble = (host: HTMLElement, id: string) => host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="assistant"][data-message-id="' + id + '"] [data-thread-find-text]');
const composer = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-goat2-composer]")!;
const box = (el: Element) => el.getBoundingClientRect();
const visible = (el: Element) => { const b = box(el); return b.width > 0 && b.height > 0 && getComputedStyle(el).visibility !== "hidden"; };

it("shows no Steer chip in a bot chat, while a coding thread keeps it on the same kind of message", async () => {
  const host = await mountBotChat(steeredConversation());
  await vi.waitFor(() => expect(userBubble(host, "4")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames();
  for (const n of ["3", "4"]) {
    const markers = [...userRow(host, n)!.querySelectorAll("[data-user-message-intent]")];
    expect(markers.filter(visible)).toEqual([]);
    expect(userRow(host, n)!.innerText).not.toContain("Steer");
  }

  // A coding thread: the same steer into a running turn keeps v1's marker.
  const lines = [user(1, "c1", "Fix the build"), started(2, "rc", ["in-c1"]), user(3, "c2", "also run the tests"), steered(4, "rc", "c2")]
    .map((l) => makeLine(l.seq as number, l.at as string, l as never) as LogLine);
  const el = document.createElement("div");
  el.style.cssText = "display:flex;flex-direction:column;width:900px;height:500px";
  document.body.append(el);
  const root = createRoot(el);
  cleanup.push(() => { act(() => root.unmount()); el.remove(); });
  await act(async () => root.render(
    createElement(V1Boundary, { style: { display: "flex", flex: 1, flexDirection: "column", minHeight: 0 } },
      createElement("div", { className: "relative flex min-h-0 flex-1 flex-col bg-background" },
        createElement(V1ThreadTimeline, { threadId: "t-coding-steer", lines, streaming: {}, onOpenThread: () => {} }))),
  ));
  await vi.waitFor(() => {
    const marker = el.querySelector('[data-message-id="req:cr-c2"] [data-user-message-intent="steer"]');
    expect(marker).toBeInstanceOf(HTMLElement);
    expect(visible(marker!)).toBe(true);
    expect(marker!.textContent).toContain("Steer");
  }, { timeout: 15000 });
});

it("keeps the rhythm: 4px inside the person's run of bubbles, 28px between speakers", async () => {
  const host = await mountBotChat(steeredConversation());
  await vi.waitFor(() => expect(userBubble(host, "4")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames();
  // Same speaker: the two steers.
  const tight = box(userBubble(host, "4")!).top - box(userBubble(host, "3")!).bottom;
  expect(tight).toBeGreaterThanOrEqual(2);
  expect(tight).toBeLessThanOrEqual(6);
  // Speaker change, no meta row between: the question, the mid-run answer, the next steer.
  const toBot = box(botBubble(host, "m-2")!).top - box(userBubble(host, "2")!).bottom;
  const toUser = box(userBubble(host, "3")!).top - box(botBubble(host, "m-2")!).bottom;
  for (const gap of [toBot, toUser]) {
    expect(gap).toBeGreaterThanOrEqual(26);
    expect(gap).toBeLessThanOrEqual(32);
  }
  // A finished answer's actions (Copy · Reply · time) attach cleanly to the right of its bubble and stay hidden at rest
  // (no vertical bloat below the bubble); v1's duplicate bottom meta container is hidden.
  const actionsSlot = host.querySelector<HTMLElement>('[data-message-id="m-1"] [data-bot-slot="actions"]');
  expect(actionsSlot).toBeInstanceOf(HTMLElement);
  const b1 = box(botBubble(host, "m-1")!);
  const a1 = box(actionsSlot!);
  expect(a1.left).toBeGreaterThanOrEqual(b1.right);
  expect(a1.top).toBeGreaterThanOrEqual(b1.top - 2);
  expect(a1.bottom).toBeLessThanOrEqual(b1.bottom + 2);
  expect(Number(getComputedStyle(actionsSlot!).opacity)).toBe(0);
  const v1Meta = host.querySelector<HTMLElement>('[data-message-id="m-1"] [data-bot-v1-meta]');
  if (v1Meta) {
    expect(getComputedStyle(v1Meta).display).toBe("none");
  }
});

it("starts a short conversation from the bottom: the latest bubble, Read and Thinking sit right above the composer", async () => {
  const host = await mountBotChat(steeredConversation());
  await vi.waitFor(() => expect(host.querySelector(".bot-live-status")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await vi.waitFor(() => expect(userRow(host, "4")?.querySelector(".bot-read-receipt")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(6);
  const latest = box(userBubble(host, "4")!);
  const read = box(userRow(host, "4")!.querySelector(".bot-read-receipt")!);
  const live = box(host.querySelector(".bot-live-status")!);
  const top = box(composer(host)).top;
  expect(read.top - latest.bottom).toBeLessThanOrEqual(10);
  expect(live.top - read.bottom).toBeLessThanOrEqual(24);
  expect(top - live.bottom).toBeLessThanOrEqual(28);
  expect(top - latest.bottom).toBeLessThanOrEqual(96);
  // Bottom-anchored: the empty space is above the first message, not between the last one and the composer.
  expect(box(userBubble(host, "1")!).top).toBeGreaterThan(100);
});

it("keeps the latest bubble right above the composer in a long conversation", async () => {
  const host = await mountBotChat(longConversation());
  await vi.waitFor(() => expect(userBubble(host, "last")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await vi.waitFor(() => {
    const top = box(composer(host)).top;
    const latest = box(userBubble(host, "last")!);
    expect(latest.bottom).toBeLessThanOrEqual(top);
    expect(top - latest.bottom).toBeLessThanOrEqual(96);
  }, { timeout: 15000 });
  const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  expect(scroller.scrollHeight).toBeGreaterThan(scroller.clientHeight);
});

// WCAG relative luminance and contrast ratio, with alpha composited over what is under it.
type Rgba = readonly [number, number, number, number];
function parse(css: string): Rgba {
  const nums = css.match(/[\d.]+/g)!.map(Number);
  return [nums[0]!, nums[1]!, nums[2]!, nums[3] ?? 1];
}
function over(top: Rgba, under: Rgba): Rgba {
  const a = top[3];
  return [top[0] * a + under[0] * (1 - a), top[1] * a + under[1] * (1 - a), top[2] * a + under[2] * (1 - a), 1];
}
function luminance([r, g, b]: Rgba): number {
  const lin = (c: number) => { const s = c / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}
function contrast(a: Rgba, b: Rgba): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}
// CIE L* (0-100), the perceived lightness step between two fills; unlike the WCAG ratio it does not shrink as the
// canvas lifts off black.
function lightness(c: Rgba): number {
  const y = luminance(c);
  return y > 216 / 24389 ? 116 * Math.cbrt(y) - 16 : (24389 / 27) * y;
}

for (const [theme, min] of [
  // Dark: on the slate canvas #171B22 (owner 2026-12-12 lifted it from #0D1117 of #5285; Grok on pure black: user
  // 1.7:1, bot surface 1.14:1 with a visible edge).
  // The WCAG ratio adds 0.05 of flare to both sides, so lifting the canvas off black compresses every ratio: the
  // #2F3540 user bubble measures 1.40:1 on the canvas. The userLift floor holds the perceived CIE L* step (measured: dark
  // 12.4, light 6.9), so the user bubble stays a clear shape. The bot's quieter fill
  // has its own floor (botLift) and an edge.
  ["dark", { user: 1.3, userLift: 11, botLift: 6 }],
  ["light", { user: 1.15, userLift: 6, botLift: 3 }],
] as const) {
  it("draws the person's and the bot's bubbles as two distinct neutral shapes on the " + theme + " canvas, with AA text", async () => {
    const host = await mountBotChat(steeredConversation(), theme);
    await vi.waitFor(() => expect(userBubble(host, "4")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
    await frames();
    const canvas = parse(getComputedStyle(host.querySelector("[data-goat2-timeline-root]")!).backgroundColor);
    const userStyle = getComputedStyle(userBubble(host, "1")!);
    const botStyle = getComputedStyle(botBubble(host, "m-1")!);
    const userBg = over(parse(userStyle.backgroundColor), canvas);
    expect(canvas[3]).toBe(1);
    // A dark canvas stays dark (#16171A is 0.0086) and the light one stays near-white (#FBFCFD is 0.9722, 1-Y = 0.0278).
    expect(theme === "dark" ? luminance(canvas) : 1 - luminance(canvas)).toBeLessThan(theme === "dark" ? 0.02 : 0.035);
    expect(contrast(userBg, canvas)).toBeGreaterThanOrEqual(min.user);
    expect(Math.abs(lightness(userBg) - lightness(canvas))).toBeGreaterThanOrEqual(min.userLift);
    const botBg = over(parse(botStyle.backgroundColor), canvas);
    expect(Math.abs(lightness(botBg) - lightness(canvas))).toBeGreaterThanOrEqual(min.botLift);
    // The two speakers' fills differ, so the surface says who speaks as well as the side.
    expect(Math.abs(lightness(botBg) - lightness(userBg))).toBeGreaterThanOrEqual(3);
    expect(parseFloat(botStyle.borderTopWidth)).toBe(1);
    expect(contrast(over(parse(botStyle.borderTopColor), botBg), canvas)).toBeGreaterThan(contrast(botBg, canvas));
    expect(parseFloat(botStyle.borderTopLeftRadius)).toBeGreaterThanOrEqual(12);
    expect(parseFloat(botStyle.paddingLeft)).toBeGreaterThanOrEqual(12);
    // Neutral only (FE-COLOR-RESTRAINT-01): the canvas is a low-chroma neutral (dark is the cool slate of #5285, spread
    // 10), and the bubble is that canvas lifted evenly, with no hue of its own: its per-channel lift stays within 6.
    const spread = (c: readonly number[]) => Math.max(c[0]!, c[1]!, c[2]!) - Math.min(c[0]!, c[1]!, c[2]!);
    expect(spread(canvas)).toBeLessThanOrEqual(12);
    expect(spread([userBg[0] - canvas[0], userBg[1] - canvas[1], userBg[2] - canvas[2]])).toBeLessThanOrEqual(6);
    // WCAG 2.2 AA body text for both speakers.
    const userText = getComputedStyle(userBubble(host, "1")!.querySelector("[data-user-message-body]") ?? userBubble(host, "1")!).color;
    const botText = getComputedStyle(botBubble(host, "m-1")!.querySelector("p") ?? botBubble(host, "m-1")!).color;
    expect(contrast(over(parse(userText), userBg), userBg)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(over(parse(botText), botBg), botBg)).toBeGreaterThanOrEqual(4.5);
  });
}


it("keeps a run of bot bubbles stable: hidden meta rows stay hidden and gaps stay put while the chat updates", async () => {
  const lines = [
    user(1, "1", "Check both machines"), started(2, "r-1", ["in-1"]),
    answer(3, "r-1", "m-a", "Starting with the Mac."),
    { seq: 4, at: at(4), type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(THREAD, "r-1", "cmd-1", at(4), { type: "command_execution", input: "uptime", exitCode: 0, output: "up 3 days" }) },
    answer(5, "r-1", "m-b", "The Mac is fine. Now the Linux box."),
    answer(6, "r-1", "m-c", "Both are fine."),
  ];
  const host = await mountBotChat(lines);
  await vi.waitFor(() => expect(botBubble(host, "m-c")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(6);
  const snapshot = () => [...host.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")]
    .map((row) => [row.dataset.timelineRowKind, row.dataset.messageId ?? "", row.dataset.botGap ?? "", row.dataset.botGroup ?? "", row.dataset.botGroupMeta ?? "", String(row.getBoundingClientRect().height > 0)].join(":"))
    .sort()
    .join("|");
  const first = snapshot();
  const shown = ["m-a", "m-b", "m-c"].filter((id) => botBubble(host, id) !== null);
  expect(shown.length).toBeGreaterThanOrEqual(2);
  // Short answers of one group stand close together, and their touching corners are tighter than the outer ones.
  for (let i = 1; i < shown.length; i++) {
    const gap = box(botBubble(host, shown[i]!)!).top - box(botBubble(host, shown[i - 1]!)!).bottom;
    expect(gap).toBeGreaterThanOrEqual(4);
    expect(gap).toBeLessThanOrEqual(8);
    const above = getComputedStyle(botBubble(host, shown[i - 1]!)!);
    expect(parseFloat(above.borderBottomLeftRadius)).toBeLessThan(parseFloat(above.borderBottomRightRadius));
    const below = getComputedStyle(botBubble(host, shown[i]!)!);
    expect(parseFloat(below.borderTopLeftRadius)).toBeLessThan(parseFloat(below.borderTopRightRadius));
  }
  // Every rescan (each DOM change re-runs it) gives the same stamps and the same visible rows.
  for (let i = 0; i < 8; i++) {
    const marker = document.createElement("span");
    host.querySelector("[data-goat2-timeline-root]")!.append(marker);
    await frames(2);
    marker.remove();
    await frames(2);
    expect(snapshot()).toBe(first);
  }
});


it("paints every row with its speaker gap and bubble group: nothing restyles a row after it is in the page", async () => {
  // Attributes written onto rows already in the page mean they painted once and then moved (the old post-paint pass).
  const records: MutationRecord[] = [];
  const observer = new MutationObserver((batch) => records.push(...batch));
  observer.observe(document.body, { subtree: true, attributes: true, attributeFilter: ["data-bot-gap", "data-bot-group", "data-bot-group-meta"] });
  cleanup.push(() => observer.disconnect());
  const host = await mountBotChat(longConversation());
  await vi.waitFor(() => expect(host.querySelectorAll('[data-timeline-row-kind="message"][data-bot-gap]').length).toBeGreaterThan(4), { timeout: 15000 });
  await frames();
  records.push(...observer.takeRecords());
  const rows = [...host.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"]')];
  expect(rows.length).toBeGreaterThan(4);
  for (const row of rows) expect(row.dataset.botGap).toMatch(/^(tight|speaker)$/);
  for (const row of rows.filter((r) => r.dataset.messageRole === "assistant")) expect(row.dataset.botGroup).toBe("single");
  expect(records.map((r) => `${r.attributeName} on ${(r.target as HTMLElement).dataset.timelineRowId ?? "?"}`)).toEqual([]);
});

it("keeps Copy, Reply, and time accessible below full-width bubbles (folded and expanded, tables/code/visuals) and in narrow panes without clipping", async () => {
  const longTableAnswer = [
    "두 코디네이터와 조율을 마쳤고, Wave 1을 여러 기기에 분산 배치해 전부 가동했습니다.",
    "",
    "### 코디네이터 조율 결과 (충돌 0건)",
    ...Array.from({ length: 12 }, (_, i) => `- 항목 ${i + 1}: 릴리즈 게이트와 디자인 시스템을 모두 검증했습니다.`),
    "",
    "| Lane | Host | Status | Notes |",
    "| --- | --- | --- | --- |",
    "| Bot-UI-CleanChat | macbook-pro | running | Clean chat feed and action bar |",
    "| Wave-5E | mac-studio | green | Composer polish |",
  ].join("\n");
  const codeAnswer = "Here is the verification command:\n\n```bash\npnpm --filter @goat2/web exec vitest run src/bot-home/BotChatGrokRhythm.browser.test.tsx\n```";
  const visualAnswer = "Chart summary:\n\n```live-html\n<div>metric card</div>\n```";
  const lines: Line[] = [
    user(1, "1", "Share the full wave status"),
    started(2, "r-1", ["in-1"]),
    answer(3, "r-1", "m-table", longTableAnswer),
    answer(4, "r-1", "m-code", codeAnswer),
    answer(5, "r-1", "m-visual", visualAnswer),
    finished(6, "r-1"),
  ];
  const host = await mountBotChat(lines, "dark");
  await vi.waitFor(() => expect(botBubble(host, "m-visual")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(4);

  // In a group only the last answer keeps its actions on screen. The others show them on hover, in the gap to the next answer.
  const checkFullWidthActions = async (id: string, chatWidth: string) => {
    const row = host.querySelector<HTMLElement>(`[data-timeline-row-kind="message"][data-message-id="${id}"]`)!;
    const lane = row.closest<HTMLElement>(".chat-content-lane")!;
    const bubble = row.querySelector<HTMLElement>("[data-thread-find-text]")!;
    const actions = row.querySelector<HTMLElement>('[data-bot-slot="actions"]')!;
    const copyBtn = actions.querySelector<HTMLButtonElement>("button[data-bot-copy]")!;
    const replyBtn = actions.querySelector<HTMLButtonElement>("button[data-bot-reply]")!;
    const timeEl = actions.querySelector<HTMLElement>("[data-bot-time]")!;
    if (id !== "m-visual") {
      await userEvent.unhover(row);
      await vi.waitFor(() => expect(Number(getComputedStyle(actions).opacity), `${id} (${chatWidth}) at rest`).toBe(0));
      actions.scrollIntoView({ block: "center" });
      await userEvent.hover(bubble);
      await vi.waitFor(() => expect(Number(getComputedStyle(actions).opacity), `${id} (${chatWidth}) hovered`).toBe(1));
      const next = host.querySelector<HTMLElement>(`[data-message-id="${id === "m-table" ? "m-code" : "m-visual"}"] [data-thread-find-text]`)!;
      const gap = box(next).top - Math.max(...[...bubble.parentElement!.children].filter((el) => el !== actions).map((el) => box(el).bottom));
      expect(gap, `${id} (${chatWidth}) gap to the next answer`).toBeLessThanOrEqual(28);
    }
    const laneBox = box(lane);
    const bubbleBox = box(bubble);
    const actionsBox = box(actions);
    const copyBox = box(copyBtn);
    const replyBox = box(replyBtn);
    const timeBox = box(timeEl);

    expect(Number(getComputedStyle(actions).opacity), `${id} (${chatWidth}) opacity`).toBe(1);
    expect(getComputedStyle(actions).pointerEvents, `${id} (${chatWidth}) pointerEvents`).toBe("auto");
    expect(actionsBox.top, `${id} (${chatWidth}) sits below bubble`).toBeGreaterThanOrEqual(bubbleBox.bottom - 1);
    expect(copyBox.left, `${id} (${chatWidth}) copy left in lane`).toBeGreaterThanOrEqual(laneBox.left - 1);
    expect(timeBox.right, `${id} (${chatWidth}) time right in lane`).toBeLessThanOrEqual(laneBox.right + 1);
    expect(copyBox.width, `${id} (${chatWidth}) copy width`).toBeGreaterThanOrEqual(24);
    expect(replyBox.width, `${id} (${chatWidth}) reply width`).toBeGreaterThanOrEqual(24);

    // Hit-test both buttons via elementFromPoint after scrolling into view.
    actions.scrollIntoView({ block: "center" });
    const freshCopy = box(copyBtn);
    const freshReply = box(replyBtn);
    const copyHit = document.elementFromPoint(freshCopy.left + freshCopy.width / 2, freshCopy.top + freshCopy.height / 2);
    const replyHit = document.elementFromPoint(freshReply.left + freshReply.width / 2, freshReply.top + freshReply.height / 2);
    expect(actions.contains(copyHit), `${id} (${chatWidth}) copy hit-test`).toBe(true);
    expect(actions.contains(replyHit), `${id} (${chatWidth}) reply hit-test`).toBe(true);
  };

  for (const widthMode of ["default", "wide", "full"] as const) {
    if (widthMode === "default") document.documentElement.removeAttribute("data-chat-width");
    else document.documentElement.setAttribute("data-chat-width", widthMode);
    await frames(3);
    await checkFullWidthActions("m-table", widthMode);
    await checkFullWidthActions("m-code", widthMode);
    await checkFullWidthActions("m-visual", widthMode);
  }
  document.documentElement.removeAttribute("data-chat-width");
  await frames(3);

  // Expand the folded table bubble ("Show more" -> "Show less") and verify actions stay accessible below the expanded bubble.
  const foldToggle = host.querySelector<HTMLButtonElement>('[data-message-id="m-table"] button[data-bot-fold-toggle]')!;
  expect(foldToggle.getAttribute("aria-expanded")).toBe("false");
  // The fade over a folded answer ends in the bubble's own fill.
  const folded = botBubble(host, "m-table")!;
  expect(getComputedStyle(folded, "::after").boxShadow).toContain(getComputedStyle(folded).backgroundColor);
  act(() => foldToggle.click());
  await frames(4);
  expect(host.querySelector<HTMLButtonElement>('[data-message-id="m-table"] button[data-bot-fold-toggle]')?.getAttribute("aria-expanded")).toBe("true");
  await checkFullWidthActions("m-table", "expanded");

  // The keyboard reaches the actions of an answer inside a group, and they show while it is there.
  const middleReply = host.querySelector<HTMLButtonElement>('[data-message-id="m-code"] button[data-bot-reply]')!;
  await userEvent.unhover(host.querySelector('[data-message-id="m-code"]')!);
  act(() => middleReply.focus());
  await vi.waitFor(() => expect(Number(getComputedStyle(middleReply.closest('[data-bot-slot="actions"]')!).opacity)).toBe(1));
  act(() => middleReply.blur());

  // Narrow 320px docked pane inside a 1000px viewport: container query moves even short-bubble actions below the bubble.
  const card = makeBotCard("t-bot-narrow", { status: "idle" } as never);
  const { transport, client } = connectedClient(card);
  const narrow = mountWithHost(
    client,
    createElement("div", { style: { width: "320px", height: "560px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })),
  );
  cleanup.push(narrow.unmount);
  const narrowSubId = threadSubId(transport);
  act(() => {
    transport.emit({ type: "thread_event", subId: narrowSubId, threadId: "t-bot-narrow", line: { v: 1, seq: 1, at: at(1), type: "item.completed", runId: "r-n", engineLocator: null, item: makeItem("t-bot-narrow", "r-n", "m-narrow", at(1), { type: "assistant_message", messageId: "m-narrow", text: "A normal prose message in a narrow 320px split pane with no table or code block.", streaming: false }) } as never });
    transport.emit({ type: "thread_caught_up", subId: narrowSubId, threadId: "t-bot-narrow", cursor: { epoch: "e1", seq: 1 } });
  });
  await vi.waitFor(() => expect(narrow.host.querySelector('[data-message-id="m-narrow"] [data-bot-slot="actions"]')).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(4);
  const narrowRow = narrow.host.querySelector<HTMLElement>('[data-message-id="m-narrow"]')!;
  const narrowLane = narrowRow.closest<HTMLElement>(".chat-content-lane")!;
  const narrowBubble = narrowRow.querySelector<HTMLElement>("[data-thread-find-text]")!;
  const narrowActions = narrowRow.querySelector<HTMLElement>('[data-bot-slot="actions"]')!;
  expect(Number(getComputedStyle(narrowActions).opacity)).toBe(1);
  expect(box(narrowActions).top).toBeGreaterThanOrEqual(box(narrowBubble).bottom - 1);
  expect(box(narrowActions).right).toBeLessThanOrEqual(box(narrowLane).right + 1);
  expect(narrowLane.scrollWidth).toBeLessThanOrEqual(narrowLane.clientWidth + 1);
});

it("keeps short answers of one group 24px apart in a narrow pane, with one row of actions under the last", async () => {
  const card = makeBotCard("t-bot-narrow-group", { status: "idle" } as never);
  const { transport, client } = connectedClient(card);
  const { host, unmount } = mountWithHost(
    client,
    createElement("div", { style: { width: "320px", height: "560px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })),
  );
  cleanup.push(unmount);
  const subId = threadSubId(transport);
  const ids = ["n-1", "n-2", "n-3"];
  act(() => {
    ids.forEach((id, i) => transport.emit({ type: "thread_event", subId, threadId: "t-bot-narrow-group", line: { v: 1, ...answer(i + 1, "r-n", id, "Short answer " + id) } as never }));
    transport.emit({ type: "thread_caught_up", subId, threadId: "t-bot-narrow-group", cursor: { epoch: "e1", seq: ids.length } });
  });
  const actionsOf = (id: string) => host.querySelector<HTMLElement>('[data-message-id="' + id + '"] [data-bot-slot="actions"]')!;
  await vi.waitFor(() => expect(actionsOf("n-3")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await userEvent.unhover(host);
  await frames(4);
  for (const [above, below] of [["n-1", "n-2"], ["n-2", "n-3"]] as const) {
    const gap = box(botBubble(host, below)!).top - box(botBubble(host, above)!).bottom;
    expect(gap).toBeGreaterThanOrEqual(22);
    expect(gap).toBeLessThanOrEqual(26);
  }
  expect(ids.map((id) => Number(getComputedStyle(actionsOf(id)).opacity))).toEqual([0, 0, 1]);
});

it("draws the New divider between two bubbles, clear of both", async () => {
  const thread = "t-bot-divider";
  await page.viewport(1000, 760);
  const card = makeBotCard(thread, { status: "idle" } as never);
  const { transport, client } = connectedClient(card);
  const { host, unmount } = mountWithHost(
    client,
    createElement("div", { style: { width: "900px", height: "500px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })),
  );
  cleanup.push(unmount);
  const subId = threadSubId(transport);
  const send = (seq: number, id: string) => transport.emit({ type: "thread_event", subId, threadId: thread, line: { v: 1, ...answer(seq, "r-d", id, "Answer " + id) } as never });
  act(() => {
    for (let i = 1; i <= 20; i++) send(i, "d-" + i);
    transport.emit({ type: "thread_caught_up", subId, threadId: thread, cursor: { epoch: "e1", seq: 20 } });
  });
  await vi.waitFor(() => expect(botBubble(host, "d-20")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(6);
  const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  await userEvent.wheel(scroller, { delta: { y: -300 } });
  await vi.waitFor(() => expect(scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight).toBeGreaterThan(150));
  await frames(4);
  act(() => { send(21, "d-21"); send(22, "d-22"); });
  // The list draws only rows near the screen, so go back down once the answers count as new.
  await vi.waitFor(() => expect(host.querySelector("[data-bot-unread-pill]")).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  act(() => { scroller.scrollTop = scroller.scrollHeight; });
  await vi.waitFor(() => expect(host.querySelector('[data-message-id="d-21"] [data-bot-unread-divider]')).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(4);
  const divider = box(host.querySelector("[data-bot-unread-divider]")!);
  expect(divider.top - box(botBubble(host, "d-20")!).bottom).toBeGreaterThanOrEqual(16);
  expect(box(botBubble(host, "d-21")!).top).toBeGreaterThanOrEqual(divider.bottom);
  // The divider starts a new group, so the corners beside it are outer corners.
  const above = getComputedStyle(botBubble(host, "d-20")!);
  expect(above.borderBottomLeftRadius).toBe(above.borderBottomRightRadius);
  const below = getComputedStyle(botBubble(host, "d-21")!);
  expect(below.borderTopLeftRadius).toBe(below.borderTopRightRadius);
});
