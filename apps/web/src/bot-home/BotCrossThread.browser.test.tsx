// Bots and threads talking to each other, as a person sees and drives it in the web and desktop app: whose row a message
// is, what a turn sent to a bot, and which bot a typed message goes to. Real BotChat, ThreadColumn, composer and menu.
import { act, createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { BotProfile } from "@goat2/contracts-rs";
import { BotChat } from "../app/BotChat.tsx";
import { __releaseComposerAttachmentDraftsForTests } from "../composerAttachmentDrafts.ts";
import { __resetComposerDraftStoreForTests } from "../composer/composerDraftStore.ts";
import { item, line } from "../host/fakeHost.ts";
import type { HostFrame, LogLine, ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest, loadWebLocale, type WebLocale } from "../i18n/index.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

const cleanup: Array<() => void> = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
  __resetComposerDraftStoreForTests({ clearStorage: true });
  await __releaseComposerAttachmentDraftsForTests();
  document.documentElement.classList.remove("dark");
  document.body.replaceChildren();
});

const at = (seq: number) => new Date(Date.UTC(2026, 11, 23, 3, 0, seq)).toISOString();
const MODEL = { instanceId: "codex", model: "gpt-5" };
const bot = (botId: string, name: string, shape: string, color: string, purpose = "") =>
  ({ botId, name, purpose, face: { shape, color, goat: shape === "goat" }, role: botId === "main" ? "main" : "member", sessionThreadId: "t-" + botId, defaultModelSelection: MODEL }) as BotProfile;
const BOTS = [bot("main", "GOAT", "goat", "goat"), bot("ops", "Ops", "drop", "ember", "Deploys and watches production"), bot("rev", "Reviewer", "squircle", "moss", "Reviews pull requests")];

const agentSend = (seq: number, id: string, senderThreadId: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "system" }, createdBy: "agent", senderThreadId, creationSource: "mcp", mode: "followup", text, clientRequestId: "c-" + id } as never);
const typed = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id } as never);
const started = (seq: number, id: string): LogLine => line(seq, at(seq), { type: "run.started", runId: "r-" + id, inputIds: [id], generation: 1, engineRef: null } as never);
const finished = (seq: number, id: string): LogLine => line(seq, at(seq), { type: "run.finished", runId: "r-" + id, outcome: "completed" } as never);
const said = (threadId: string, seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: "r-" + id, engineLocator: null, item: item(threadId, "r-" + id, "a-" + seq, at(seq), { type: "assistant_message", messageId: "a-" + seq, text, streaming: false } as never) } as never);
const sentTo = (threadId: string, seq: number, id: string, target: string, text: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: "r-" + id, engineLocator: null, item: item(threadId, "r-" + id, "s-" + seq, at(seq), {
    type: "dynamic_tool", toolName: "goat_thread_send", input: { threadId: target, text }, output: { threadId: target, messageId: "m-" + seq } } as never) } as never);

async function open(options: { kind: "bot" | "user"; lines: LogLine[]; theme?: "light" | "dark"; locale?: WebLocale; cards?: ThreadCard[]; height?: number }) {
  await page.viewport(1000, 820);
  if (options.locale) { await loadWebLocale(options.locale); setWebLocaleForTest(options.locale); } else setWebLocaleForTest("en");
  document.documentElement.classList.toggle("dark", options.theme === "dark");
  document.documentElement.style.colorScheme = options.theme ?? "light";
  const card = options.kind === "bot" ? makeBotCard("t-main") : makeBotCard("t-code", { kind: "user", botId: null, title: "Release train" });
  const { transport, client } = connectedClient(card);
  const feed = transport.sent.find((frame) => frame.type === "subscribe_cards");
  const subId = feed?.type === "subscribe_cards" ? feed.subId : "";
  for (const profile of BOTS) transport.emit({ type: "bot_changed", subId, bot: profile } as unknown as HostFrame);
  for (const extra of options.cards ?? []) transport.emit({ type: "card_changed", subId, card: extra });
  await expect.poll(() => Object.keys(client.getSnapshot().state.bots).length).toBe(BOTS.length);
  const mount = () => mountWithHost(client, createElement("div", { "data-shot": "", style: { width: "820px", height: (options.height ?? 640) + "px", display: "flex", background: "var(--background)" } },
    options.kind === "bot"
      ? createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })
      : createElement(ThreadColumn, { card, onStarted: () => {} })));
  let mounted = mount();
  cleanup.push(() => mounted.unmount());
  await expect.poll(() => threadSubId(transport)).not.toBe("");
  const threadSub = threadSubId(transport);
  for (const entry of options.lines) transport.emit({ type: "thread_event", subId: threadSub, threadId: card.id, line: { ...entry, seq: entry.seq + 1 } });
  transport.emit({ type: "thread_caught_up", subId: threadSub, threadId: card.id, cursor: { epoch: "e1", seq: options.lines.length + 1 } });
  const later = (...lines: LogLine[]) => {
    for (const entry of lines) transport.emit({ type: "thread_event", subId: threadSub, threadId: card.id, line: { ...entry, seq: entry.seq + 1 } });
  };
  return { transport, client, later, host: () => mounted.host, remount: () => { mounted.unmount(); mounted = mount(); } };
}

/** The app's own frame, once nothing on the page is still fading in. */
async function shot(path: string) {
  await expect.poll(() => document.getAnimations().filter((animation) => animation.playState === "running" && animation.effect?.getTiming().iterations !== Infinity).length).toBe(0);
  await page.screenshot({ element: document.querySelector<HTMLElement>("[data-shot]")!, path });
}

const editor = () => document.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
const bar = () => document.querySelector<HTMLElement>("[data-composer-bot-target]");
const rows = () => [...document.querySelectorAll<HTMLElement>("[data-cross-thread-row]")];
type Sent = { type: string; text?: string; mode?: string; contextRecords?: Array<Record<string, unknown>>; reqId: string };
const sends = (transport: { sent: unknown[] }) => (transport.sent as Sent[]).filter((frame) => frame.type === "send_input");
async function type(text: string) {
  editor().focus();
  await userEvent.keyboard(text.replaceAll("[", "[[").replaceAll("{", "{{"));
}
async function pick(query: string) {
  await type("@" + query);
  await expect.poll(() => document.querySelector('[data-composer-item-kind="bot"][data-highlighted="true"]')).not.toBeNull();
  await userEvent.keyboard("{Enter}");
}

const CODE_LINES = [
  typed(1, "i1", "Ship the release when the checks are green."), started(2, "i1"),
  sentTo("t-code", 3, "i1", "t-ops", "Deploy **2.4.1** to staging\n\nTell me when it is up."),
  said("t-code", 4, "i1", "Checks are green. I asked Ops to deploy to staging."), finished(5, "i1"),
  agentSend(6, "i2", "t-ops", "Staging is up on **2.4.1**\n\n- Health checks pass\n- No error spikes"), started(7, "i2"),
  said("t-code", 8, "i2", "Staging looks healthy."), finished(9, "i2"),
  agentSend(10, "i3", "t-lane", "Changelog is ready for review"), started(11, "i3"),
  said("t-code", 12, "i3", "Thanks, reading it now."), finished(13, "i3"),
];
const LANE = makeBotCard("t-lane", { kind: "user", botId: null, title: "Write the changelog" });

it.each([["light", "en"], ["dark", "ko"]] as const)("shows whose message each row is in a coding thread (%s, %s)", async (theme, locale) => {
  const { transport } = await open({ kind: "user", lines: CODE_LINES, theme, locale, cards: [LANE], height: 700 });
  await expect.poll(() => rows().length).toBe(3);
  const [sent, fromBot, fromThread] = rows();
  expect(sent!.textContent).toContain(locale === "ko" ? "Ops에게 보냄" : "Sent to Ops");
  // This host sent no preview, so the line comes from the call's text, in its own chunk.
  await vi.waitFor(() => expect(sent!.textContent).toContain("Deploy 2.4.1 to staging"));
  expect(fromBot!.dataset.crossThreadRow).toBe("bot");
  expect(fromBot!.textContent).toContain("Staging is up on 2.4.1");
  expect(fromThread!.dataset.crossThreadRow).toBe("thread");
  expect(fromThread!.textContent).toContain("Write the changelog");
  // Only a bot has a face, and no face moves.
  expect(sent!.querySelector("[data-still-bot-face]")).not.toBeNull();
  expect(fromBot!.querySelector("[data-still-bot-face]")).not.toBeNull();
  expect(fromThread!.querySelector("[data-still-bot-face]")).toBeNull();
  expect(rows().flatMap((row) => row.getAnimations({ subtree: true }))).toEqual([]);
  // Another agent's words start at the left edge of the column; the person's bubble ends at its right edge.
  const own = document.querySelector<HTMLElement>("[data-user-message-body]")!.closest<HTMLElement>("[data-user-message-bubble]")!.getBoundingClientRect();
  const agent = fromBot!.getBoundingClientRect();
  expect(own.left - agent.left).toBeGreaterThan(100);
  expect(Math.abs(own.right - agent.right)).toBeLessThanOrEqual(2);
  expect(fromBot!.getBoundingClientRect().height).toBeLessThanOrEqual(44);
  await shot("../../.vitest/bot-cross-thread-rows-" + theme + "-" + locale + ".png");
  const before = transport.sent.length;
  fromBot!.querySelector<HTMLButtonElement>("button[aria-expanded]")!.click();
  await expect.poll(() => fromBot!.querySelector("[data-cross-thread-body] li")?.textContent).toBe("Health checks pass");
  expect(transport.sent.length).toBe(before);
  await shot("../../.vitest/bot-cross-thread-open-" + theme + "-" + locale + ".png");
});

const CHAT_LINES = [
  typed(1, "i1", "How is the release going?"), started(2, "i1"), said("t-main", 3, "i1", "Waiting for staging."), finished(4, "i1"),
  agentSend(5, "i2", "t-ops", "Staging deploy started"), started(6, "i2"), finished(7, "i2"),
  agentSend(8, "i3", "t-ops", "Staging is up"), started(9, "i3"), finished(10, "i3"),
  agentSend(11, "i4", "t-lane", "Worker chatter nobody asked for"), started(12, "i4"), said("t-main", 13, "i4", "Staging is up. Shall I release?"), finished(14, "i4"),
];

it("keeps another bot's updates in the bot chat as one row and leaves a worker's out", async () => {
  await open({ kind: "bot", lines: CHAT_LINES, cards: [LANE] });
  await expect.poll(() => rows().length).toBe(1);
  expect(rows()[0]!.textContent).toContain("Ops");
  expect(rows()[0]!.textContent).toContain("Staging is up");
  expect(rows()[0]!.textContent).toContain("2 updates");
  expect(document.body.textContent).not.toContain("Worker chatter");
  rows()[0]!.querySelector<HTMLButtonElement>("button[aria-expanded]")!.click();
  await expect.poll(() => rows()[0]!.querySelector("[data-cross-thread-body]")?.textContent).toContain("Staging deploy started");
});

it("sends to the bot picked at the start, and to this chat's bot again afterwards", async () => {
  const { transport, client, remount } = await open({ kind: "bot", lines: CHAT_LINES });
  await type("@");
  await expect.poll(() => document.querySelectorAll('[data-composer-item-kind="bot"]').length).toBe(2);
  await shot("../../.vitest/bot-mention-menu-light-en.png");
  await userEvent.keyboard("{Backspace}");
  await pick("ops");
  await expect.poll(() => bar()?.textContent).toContain("Sending to Ops");
  expect(sends(transport)).toHaveLength(0);
  expect(editor().textContent).toBe("");
  // The recipient is part of the draft: leaving and coming back keeps it, also before a word is typed.
  remount();
  await expect.poll(() => bar()?.textContent).toContain("Sending to Ops");
  await type("Roll back to 2.4.0");
  await shot("../../.vitest/bot-target-bar-light-en.png");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  expect(sends(transport)[0]).toMatchObject({ text: "Roll back to 2.4.0", mode: "followup", contextRecords: [{ kind: "bot", botId: "ops", name: "Ops" }] });
  await expect.poll(bar).toBeNull();
  // Accepted into the other bot's chat: its row leaves this one.
  await expect.poll(() => document.querySelector("[data-bot-timeline]")?.textContent).toContain("Roll back to 2.4.0");
  transport.emit({ type: "command_result", reqId: sends(transport)[0]!.reqId, ok: true } as unknown as HostFrame);
  await expect.poll(() => document.querySelector("[data-bot-timeline]")?.textContent).not.toContain("Roll back to 2.4.0");
  await type("Thanks");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(2);
  expect(sends(transport)[1]!.contextRecords).toBeUndefined();
  expect(client.getSnapshot().connection).toBe("open");
});

it("names a bot picked mid-sentence without sending to it", async () => {
  const { transport } = await open({ kind: "bot", lines: CHAT_LINES });
  await type("Ask ");
  await pick("rev");
  await expect.poll(() => document.querySelector('[data-composer-chip="bot"]')?.textContent).toContain("Reviewer");
  expect(bar()).toBeNull();
  await type("to look");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  expect(sends(transport)[0]!.text).toBe("Ask [Bot: Reviewer](thread:t-rev) to look");
  expect(sends(transport)[0]!.contextRecords).toEqual([{ kind: "thread", mentionId: "thread_1", threadId: "t-rev", title: "Reviewer", botId: "rev" }]);
});

it("clears the recipient with Backspace at the start and keeps the text", async () => {
  await open({ kind: "bot", lines: CHAT_LINES });
  await pick("ops");
  await type("Hold on");
  await expect.poll(bar).not.toBeNull();
  await userEvent.keyboard("{Home}{Backspace}");
  await expect.poll(bar).toBeNull();
  expect(editor().textContent).toBe("Hold on");
});

it("refuses a session command addressed to another bot instead of resetting this one", async () => {
  const { transport } = await open({ kind: "bot", lines: CHAT_LINES });
  await pick("ops");
  await type("/clear");
  await userEvent.keyboard("{Escape}{Enter}");
  await expect.poll(() => document.body.textContent).toContain("Open Ops's chat to use this command");
  expect((transport.sent as Sent[]).some((frame) => frame.type === "clear_session" || frame.type === "send_input")).toBe(false);
});

it("puts a bot chip in a coding thread, where every pick is a reference", async () => {
  const { transport } = await open({ kind: "user", lines: CODE_LINES, theme: "dark", locale: "ko", cards: [LANE] });
  await pick("ops");
  await expect.poll(() => document.querySelector('[data-composer-chip="bot"]')?.textContent).toContain("Ops");
  await shot("../../.vitest/bot-chip-dark-ko.png");
  await type("상태 확인해 줘");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  expect(sends(transport)[0]!.contextRecords?.map((record) => record.kind)).toEqual(["thread"]);
});

it("keeps the recipient while Backspace is held", async () => {
  await open({ kind: "bot", lines: CHAT_LINES });
  await pick("ops");
  await expect.poll(bar).not.toBeNull();
  editor().dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", repeat: true, bubbles: true, cancelable: true }));
  // The held key was handled before the letter typed after it shows.
  await userEvent.keyboard("x");
  await expect.poll(() => editor().textContent).toContain("x");
  expect(bar()).not.toBeNull();
  await userEvent.keyboard("{Backspace}");
  await expect.poll(() => editor().textContent).not.toContain("x");
  expect(bar()).not.toBeNull();
  await userEvent.keyboard("{Backspace}");
  await expect.poll(bar).toBeNull();
});

const refuse = (transport: { emit: (frame: HostFrame) => void }, frame: Sent) =>
  transport.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "refused", message: "Not available.", retryable: false } } as unknown as HostFrame);
const copyButton = () => [...document.querySelectorAll("button")].find((button) => button.textContent === "Copy to composer");
const question = [
  line(15, at(15), { type: "item.completed", runId: "r-i4", engineLocator: null, item: item("t-main", "r-i4", "ask", at(15), { type: "user_input_request", requestId: "req-q",
    questions: [{ id: "env", header: "Environment", question: "Which environment?", options: [{ label: "Staging", description: "" }, { label: "Production", description: "" }], allowCustomAnswer: true }] } as never) } as never),
  line(16, at(16), { type: "request.opened", requestId: "req-q", kind: "question", runId: "r-i4", itemId: "ask", origin: "agent", responseMode: "async", summary: "Which environment?" } as never),
];
const answered = line(17, at(17), { type: "request.resolved", requestId: "req-q", outcome: "answered", answers: { env: "Staging" } } as never);

it("keeps a set-aside draft's recipient when a failed message is copied during a question", async () => {
  const { transport, later } = await open({ kind: "bot", lines: CHAT_LINES });
  await type("Any news?");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  refuse(transport, sends(transport)[0]!);
  await expect.poll(copyButton).toBeDefined();
  await pick("ops");
  await type("Roll back prod");
  later(...question);
  await expect.poll(() => document.body.textContent).toContain("Which environment?");
  await expect.poll(() => editor().textContent).not.toContain("Roll back prod");
  expect(bar()).toBeNull();
  copyButton()!.click();
  await expect.poll(() => editor().textContent).toBe("Any news?");
  later(answered);
  await expect.poll(() => editor().textContent).toBe("Roll back prod");
  await expect.poll(() => bar()?.textContent).toContain("Sending to Ops");
  editor().focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(2);
  expect(sends(transport)[1]).toMatchObject({ text: "Roll back prod", contextRecords: [{ kind: "bot", botId: "ops" }] });
});

it("does not copy another bot's failed message into the answer to a question", async () => {
  const { transport, later } = await open({ kind: "bot", lines: CHAT_LINES });
  await pick("ops");
  await type("Roll back");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  refuse(transport, sends(transport)[0]!);
  await expect.poll(copyButton).toBeDefined();
  await type("Thanks");
  later(...question);
  await expect.poll(() => document.body.textContent).toContain("Which environment?");
  await expect.poll(() => editor().textContent).toBe("");
  copyButton()!.click();
  await expect.poll(() => document.body.textContent).toContain("Answer the pending request first.");
  expect(editor().textContent).toBe("");
  later(answered);
  await expect.poll(() => editor().textContent).toBe("Thanks");
  expect(bar()).toBeNull();
});

it("uploads a file without tying it to this chat, so another bot can receive it", async () => {
  const { transport } = await open({ kind: "bot", lines: CHAT_LINES });
  (transport as { uploadHttpBase?: string }).uploadHttpBase = location.origin;
  transport.emit({ type: "bot_changed", subId: "", bot: BOTS[1] } as unknown as HostFrame);
  await pick("ops");
  const data = new DataTransfer();
  data.items.add(new File(["boot ok"], "deploy.log", { type: "text/plain" }));
  const uploads = () => (transport.sent as Array<Sent & { threadId?: string }>).filter((frame) => frame.type === "create_attachment_upload_url");
  editor().dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  await expect.poll(() => uploads().length).toBe(1);
  expect(uploads()[0]!.threadId).toBeUndefined();
});

it("gives a refused message back with its recipient", async () => {
  const { transport } = await open({ kind: "bot", lines: CHAT_LINES });
  await pick("ops");
  await type("Roll back");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  transport.emit({ type: "command_result", reqId: sends(transport)[0]!.reqId, ok: false, error: { code: "not_found", reason: "bot_target_unavailable", message: "Bot \"Ops\" is not available.", retryable: false } } as unknown as HostFrame);
  const copy = () => [...document.querySelectorAll("button")].find((button) => button.textContent === "Copy to composer");
  await expect.poll(copy).toBeDefined();
  expect(bar()).toBeNull();
  copy()!.click();
  await expect.poll(() => bar()?.textContent).toContain("Sending to Ops");
  expect(editor().textContent).toBe("Roll back");
});

it("leaves this bot's open approval alone when the message goes to another bot", async () => {
  const approval = line(15, at(15), { type: "request.opened", requestId: "req-1", runId: "r-i4", itemId: null, kind: "approval", summary: "Run the release script", openedAt: at(15) } as never);
  const { transport } = await open({ kind: "bot", lines: [...CHAT_LINES.slice(0, -1), approval] });
  await expect.poll(() => document.body.textContent).toContain("Run the release script");
  await pick("ops");
  await type("Hold the rollout");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => sends(transport).length).toBe(1);
  expect(sends(transport)[0]!.contextRecords?.[0]).toMatchObject({ kind: "bot", botId: "ops" });
  expect((transport.sent as Sent[]).filter((frame) => frame.type === "resolve_request")).toEqual([]);
});


it("adds an update that arrives after the first one is on screen", async () => {
  const { later } = await open({ kind: "bot", lines: CHAT_LINES.slice(0, 7) });
  await expect.poll(() => rows()[0]?.textContent).toContain("Staging deploy started");
  expect(rows()[0]!.textContent).not.toContain("updates");
  later(...CHAT_LINES.slice(7, 10));
  await expect.poll(() => rows()[0]?.textContent).toContain("2 updates");
  expect(rows()).toHaveLength(1);
  expect(rows()[0]!.textContent).toContain("Staging is up");
  later(agentSend(11, "i5", "t-ops", "Smoke tests pass"), started(12, "i5"), finished(13, "i5"));
  await expect.poll(() => rows()[0]?.textContent).toContain("3 updates");
  expect(rows()[0]!.textContent).toContain("Smoke tests pass");
});
