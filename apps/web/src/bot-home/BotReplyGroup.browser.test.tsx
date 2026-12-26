// Owner report 2026-12-26: consecutive bot replies stand together. The gap inside a group is the same whatever the replies hold
// and however wide the pane is, and Copy, Reply and the time lie once, under the last one. Measured in Chromium.
import { act, createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-chat-width");
});

const REPLIES: ReadonlyArray<readonly [string, string]> = [
  ["text", "Checking staging now."],
  ["list", "Staging runs `2.4.1` and every health check passes:\n\n- **API**: 200 in 41 ms\n- **Worker queue**: empty\n\n> The last alert closed at 14:52."],
  ["code", "```bash\npnpm --filter @goat2/web test\n```"],
  ["table", "| Lane | Host |\n| --- | --- |\n| Web | mac-studio |\n| iOS | macbook |"],
  ["folded", Array.from({ length: 24 }, (_, i) => "- Check " + (i + 1) + " passed on every machine.").join("\n")],
  ["visual", "```live-html\n<div>metric card</div>\n```"],
  ["last", "Nothing else needs you."],
];
const IDS = REPLIES.map(([id]) => id);
const EARLIER = IDS.slice(0, -1);
const at = (seq: number) => new Date(Date.UTC(2026, 11, 26, 6, 9, seq)).toISOString();

const row = (id: string) => document.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="' + id + '"]')!;
const bubble = (id: string) => row(id).querySelector<HTMLElement>("[data-thread-find-text]")!;
const actions = (id: string) => row(id).querySelector<HTMLElement>('[data-bot-slot="actions"]')!;
const menuButton = (id: string) => actions(id).querySelector<HTMLButtonElement>("button[data-bot-message-menu]")!;
const box = (el: Element) => el.getBoundingClientRect();
const opacity = (el: Element) => Number(getComputedStyle(el).opacity);
const tops = () => IDS.map((id) => Math.round(box(bubble(id)).top * 10) / 10);

/** The whole group in a pane tall enough to draw every reply. */
async function open(width: number, theme: "light" | "dark" = "light") {
  await page.viewport(1240, 2400);
  setWebLocaleForTest("en");
  const thread = "t-group-" + width + theme;
  const card = makeBotCard(thread, { status: "idle" } as never);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { style: { background: "var(--surface-well)", width: width + "px", height: "2300px", display: "flex" } },
    createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(() => act(() => mounted.unmount()));
  document.documentElement.classList.toggle("dark", theme === "dark");
  await expect.poll(() => threadSubId(transport)).not.toBe("");
  const subId = threadSubId(transport);
  REPLIES.forEach(([id, text], i) => transport.emit({ type: "thread_event", subId, threadId: thread, line: { v: 1, seq: i + 1, at: at(i + 1), type: "item.completed", runId: "r-g", engineLocator: null,
    item: makeItem(thread, "r-g", id, at(i + 1), { type: "assistant_message", messageId: id, text, streaming: false }) } as never }));
  transport.emit({ type: "thread_caught_up", subId, threadId: thread, cursor: { epoch: "e1", seq: REPLIES.length } });
  await expect.poll(() => IDS.every((id) => row(id) !== null && actions(id) !== null)).toBe(true);
  await expect.poll(() => row("visual").querySelector("[data-live-visual]")).not.toBeNull();
  await expect.poll(() => row("folded").querySelector("[data-bot-fold-toggle]")).not.toBeNull();
  // Heights settle once code and the visual are drawn.
  let before = "";
  await expect.poll(() => { const now = tops().join(); const same = now === before; before = now; return same; }, { interval: 300 }).toBe(true);
}

/** Free height between a reply and the next one, with anything the reply draws under its bubble counted as the reply. */
function gapAfter(id: string): number {
  return box(bubble(IDS[IDS.indexOf(id) + 1]!)).top - box(bubble(id)).bottom;
}

it.each([[1160, "light"], [1160, "dark"], [700, "light"], [420, "light"], [320, "dark"]] as const)("keeps every pair of replies 6px apart whatever they hold (%ipx, %s)", async (width, theme) => {
  await open(width, theme);
  // The pointer rests on the last reply, so no earlier one is hovered.
  await userEvent.hover(bubble("last"));
  for (const mode of ["default", "wide", "full"]) {
    if (mode === "default") document.documentElement.removeAttribute("data-chat-width");
    else document.documentElement.setAttribute("data-chat-width", mode);
    for (const id of EARLIER) await expect.poll(() => Math.abs(gapAfter(id) - 6), { message: mode + ": gap after " + id }).toBeLessThanOrEqual(0.6);
  }
  // Copy, Reply and the time show once, under the last bubble.
  const shown = [...document.querySelectorAll("[data-bot-slot='actions'] :is([data-bot-time], button[data-bot-copy], button[data-bot-reply])")];
  expect(shown).toHaveLength(3);
  for (const el of shown) expect(actions("last").contains(el)).toBe(true);
  expect(opacity(actions("last"))).toBe(1);
  expect(box(actions("last")).top).toBeGreaterThanOrEqual(box(bubble("last")).bottom);
  expect(EARLIER.map((id) => opacity(actions(id)))).toEqual(EARLIER.map(() => 0));
});

it.each([1160, 320])("shows an earlier reply's menu beside its bubble without moving anything (%ipx)", async (width) => {
  await open(width);
  const rest = tops();
  for (const id of EARLIER) {
    await userEvent.hover(bubble(id), { position: { x: 20, y: 12 } });
    await expect.poll(() => opacity(actions(id)), { message: id + " hovered" }).toBe(1);
    const button = box(menuButton(id));
    const own = box(bubble(id));
    const lane = box(row(id).closest(".chat-content-lane")!);
    expect(Math.min(button.width, button.height)).toBeGreaterThanOrEqual(24);
    expect(button.left, id + " clear of the words").toBeGreaterThanOrEqual(own.right);
    expect(button.top, id + " within the bubble's height").toBeGreaterThanOrEqual(own.top);
    expect(button.bottom, id + " within the bubble's height").toBeLessThanOrEqual(own.bottom);
    expect(button.right, id + " inside the lane").toBeLessThanOrEqual(lane.right + 1);
    expect(menuButton(id).contains(document.elementFromPoint(button.left + button.width / 2, button.top + button.height / 2)), id + " can be pressed").toBe(true);
    expect(tops()).toEqual(rest);
  }
});

it("copies and replies to an earlier reply from its menu, with the mouse and the keyboard", async () => {
  const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  cleanup.push(() => writeText.mockRestore());
  await open(320);
  const rest = tops();
  const popup = () => document.querySelector<HTMLElement>("[data-bot-message-menu-popup]");
  await userEvent.hover(bubble("list"), { position: { x: 20, y: 12 } });
  await userEvent.click(menuButton("list"));
  await expect.poll(popup).not.toBeNull();
  expect(popup()!.querySelector("[data-bot-time]")?.textContent).toMatch(/\d:09/);
  expect(tops()).toEqual(rest);
  await userEvent.click(popup()!.querySelector("[data-bot-copy]")!);
  expect(writeText).toHaveBeenCalledWith(REPLIES[1]![1]);
  await expect.poll(() => menuButton("list").getAttribute("aria-label")).toBe("Copied");
  await expect.poll(popup).toBeNull();

  // Keyboard focus alone shows the button, and Enter opens the menu.
  await userEvent.hover(bubble("last"));
  await expect.poll(() => opacity(actions("text"))).toBe(0);
  menuButton("text").focus();
  await expect.poll(() => opacity(actions("text"))).toBe(1);
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => popup()?.contains(document.activeElement)).toBe(true);
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => document.activeElement).toBe(menuButton("text"));
  await userEvent.keyboard("{Enter}");
  await expect.poll(popup).not.toBeNull();
  await userEvent.click(popup()!.querySelector("[data-bot-reply]")!);
  await expect.poll(() => document.querySelector("[data-composer-quote]")?.textContent).toContain("Checking staging now.");
  // Reply leaves the keyboard in the composer.
  await expect.poll(popup).toBeNull();
  expect(document.activeElement?.closest("[data-goat2-composer]")).not.toBeNull();
});

const LONG_NAME = "quarterly-infrastructure-cost-and-capacity-review-for-every-region-final-version-2026-12-26.zip";
const TABLE = REPLIES.find(([id]) => id === "table")![1];
interface Reply { readonly id: string; readonly text: string; readonly file?: string }

/** A pane of its own for a few replies. Returns a function that adds more. */
async function openReplies(thread: string, width: number, replies: readonly Reply[]) {
  await page.viewport(1240, 800);
  setWebLocaleForTest("en");
  const card = makeBotCard(thread, { status: "idle" } as never);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { "data-shot": "", style: { background: "var(--surface-well)", width: width + "px", height: "640px", display: "flex" } },
    createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(() => act(() => mounted.unmount()));
  await expect.poll(() => threadSubId(transport)).not.toBe("");
  const subId = threadSubId(transport);
  let seq = 0;
  const add = (more: readonly Reply[]) => {
    for (const { id, text, file } of more) {
      seq += 1;
      const attachments = file === undefined ? {} : { attachments: [{ type: "file", id: "att-" + id, name: file, mimeType: "application/zip", sizeBytes: 2048 }] };
      transport.emit({ type: "thread_event", subId, threadId: thread, line: { v: 1, seq, at: at(seq), type: "item.completed", runId: "r-p", engineLocator: null,
        item: makeItem(thread, "r-p", id, at(seq), { type: "assistant_message", messageId: id, text, streaming: false, ...attachments } as never) } as never });
    }
  };
  add(replies);
  transport.emit({ type: "thread_caught_up", subId, threadId: thread, cursor: { epoch: "e1", seq } });
  await expect.poll(() => actions(replies.at(-1)!.id)).not.toBeNull();
  return add;
}

const overlap = (a: DOMRect, b: DOMRect) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0.5 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 0.5;
const buttonNames = (id: string) => [...actions(id).querySelectorAll("button")].map((button) => button.getAttribute("aria-label"));

/** Waits until the chat's elements have not changed for a moment, so a pass that is already due cannot hide a missing one. */
async function quiet() {
  let last = performance.now();
  const observer = new MutationObserver(() => { last = performance.now(); });
  observer.observe(document.querySelector("[data-goat2-timeline-root]")!, { childList: true, subtree: true, attributes: true });
  await expect.poll(() => performance.now() - last, { interval: 100 }).toBeGreaterThan(500);
  observer.disconnect();
}

it.each([["words", "Checking both hosts now."], ["a table", TABLE]] as const)("gives the reply above the New divider the menu of a middle reply once the divider is dismissed (%s)", async (label, text) => {
  const older = Array.from({ length: 16 }, (_, i) => ({ id: "old-" + i, text: "Older answer " + i }));
  const add = await openReplies("t-group-dismiss-" + label.length, 320, [...older, { id: "above", text }]);
  await quiet();
  const scroller = document.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  await userEvent.wheel(scroller, { delta: { y: -100 } });
  await expect.poll(() => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight).toBeGreaterThan(60);
  await quiet();
  add([{ id: "below", text: "Both hosts are up." }, { id: "end", text: "Nothing else." }]);
  await expect.poll(() => document.querySelector("[data-bot-unread-pill]")).not.toBeNull();
  // The divider starts a group, so the reply above it ends one.
  await expect.poll(() => row("above").dataset.botGroup).toBe("last");
  await expect.poll(() => buttonNames("above")).toEqual(["Copy this message", "Reply to this message"]);
  await quiet();

  await userEvent.click(document.querySelector('[data-bot-unread-pill] button[aria-label="Dismiss new messages"]')!);
  await expect.poll(() => row("above").dataset.botGroup, { interval: 16 }).toBe("middle");
  // At once: any later change in the chat would place the actions again and hide a pass that never ran.
  for (let i = 0; i < 6; i++) await new Promise((resolve) => requestAnimationFrame(resolve));
  expect(buttonNames("above")).toEqual(["Message actions"]);
  expect(actions("above").querySelector("[data-bot-time]")).toBeNull();
  await userEvent.hover(bubble("above"));
  await expect.poll(() => opacity(actions("above"))).toBe(1);
  expect(overlap(box(menuButton("above")), box(bubble("above")))).toBe(false);
  expect(box(actions("above")).right).toBeLessThanOrEqual(box(row("above").closest(".chat-content-lane")!).right + 1);
});

it.each([860, 320])("keeps a reply's menu beside its words, clear of the file under them (%ipx)", async (width) => {
  await openReplies("t-group-file-" + width, width, [{ id: "with-file", text: "The report is ready.", file: "report.zip" }, { id: "after", text: "Anything else?" }]);
  await userEvent.hover(bubble("with-file"), { position: { x: 20, y: 12 } });
  await expect.poll(() => opacity(actions("with-file"))).toBe(1);
  const menu = box(menuButton("with-file"));
  const words = box(bubble("with-file"));
  expect(menu.left).toBeGreaterThanOrEqual(words.right);
  expect(menu.top).toBeGreaterThanOrEqual(words.top - 1);
  expect(menu.bottom).toBeLessThanOrEqual(words.bottom + 1);
  const file = [...row("with-file").querySelectorAll("button")].filter((button) => button.closest("[data-bot-slot]") === null && button.closest("[data-bot-v1-meta]") === null);
  expect(file.length).toBeGreaterThan(0);
  for (const button of file) expect(overlap(menu, box(button)), button.getAttribute("aria-label")!).toBe(false);
});

it.each([["words and a file", "The report is ready."], ["only a file", ""]] as const)("keeps a long file name inside a 320px pane (%s)", async (label, text) => {
  await openReplies("t-group-long-" + (text === "" ? "only" : "words"), 320, [{ id: "long", text, file: LONG_NAME }, { id: "after", text: "Anything else?" }]);
  const lane = box(row("long").closest(".chat-content-lane")!);
  const name = [...row("long").querySelectorAll("span")].find((span) => span.textContent === LONG_NAME)!;
  const line = name.closest("button")!.parentElement!;
  expect(box(line).width, label).toBeGreaterThan(150);
  expect(box(line).right, label).toBeLessThanOrEqual(lane.right + 1);
  // Only a reply with words has actions.
  if (text === "") return;
  // The file takes no room from the bubble: its words stay on one line, like the reply after it.
  expect(Math.abs(box(bubble("long")).height - box(bubble("after")).height)).toBeLessThanOrEqual(1);
  await userEvent.hover(name);
  await expect.poll(() => opacity(actions("long"))).toBe(1);
  expect(box(menuButton("long")).right).toBeLessThanOrEqual(lane.right + 1);
  expect(overlap(box(menuButton("long")), box(line)), label).toBe(false);
});
