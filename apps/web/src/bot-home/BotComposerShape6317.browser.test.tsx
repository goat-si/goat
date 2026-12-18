// Issue #6317 (Bot chat, Windows dark theme): the composer was a bordered box only while a status line was attached and
// a bare underline otherwise (composer style "minimal"), it stayed 40.75rem wide whatever Chat width said while the
// answers above it used the setting, and the last answer faded into the page even when the chat was scrolled to the very
// end. These tests measure the real composer and the real Bot chat in Chromium.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { ThreadId } from "@goat2/contracts";
import { BotChat } from "../app/BotChat.tsx";
import { ComposerBannerStack } from "../components/chat/ComposerBannerStack.tsx";
import { backgroundWorkBannerItem } from "../components/chat/ThreadActivityBanners.tsx";
import { V1ThreadComposer } from "../composer/V1ThreadComposer.tsx";
import { item as makeItem } from "../host/fakeHost.ts";
import { V1I18n } from "../i18n.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 60_000 });

const html = document.documentElement;
const wasDark = html.classList.contains("dark");
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  html.removeAttribute("data-composer-style");
  html.removeAttribute("data-chat-width");
  html.classList.toggle("dark", wasDark);
  setWebLocaleForTest(null);
});

async function frames(n = 3) {
  for (let i = 0; i < n; i++) await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
}

const TRANSPARENT = "rgba(0, 0, 0, 0)";

/** The layer that draws the composer card: it has a fill and a visible edge (a border or a 1px ring). */
function composerCard(composer: Element) {
  const layers = [
    composer.querySelector<HTMLElement>('[data-slot="composer-host"]')!,
    composer.querySelector<HTMLElement>("[data-chat-composer-main-surface]")!,
  ];
  for (const layer of layers) {
    const style = getComputedStyle(layer);
    const fill = style.backgroundColor !== TRANSPARENT;
    const edges = (["Top", "Left", "Right"] as const).map(
      (side) => parseFloat(style.getPropertyValue("border-" + side.toLowerCase() + "-width")) > 0 &&
        style.getPropertyValue("border-" + side.toLowerCase() + "-color") !== TRANSPARENT,
    );
    const border = edges.every(Boolean);
    // A ring is a spread shadow (0 0 0 1px), or the top and side offsets of one (0 -1px / ±1px 0).
    const ring = /\) 0px 0px 0px 1px/.test(style.boxShadow) ||
      [/\) 0px -1px 0px 0px/, /\) -1px 0px 0px 0px/, /\) 1px 0px 0px 0px/].every((re) => re.test(style.boxShadow));
    if (fill && (border || ring)) {
      const rect = layer.getBoundingClientRect();
      return { layer: layer.matches('[data-slot="composer-host"]') ? "host" : "main", left: rect.left, right: rect.right, height: rect.height };
    }
  }
  return null;
}

describe("#6317 bot composer keeps one shape", () => {
  for (const style of ["floating", "minimal", "docked"] as const) {
    it("draws a bounded box with and without an attached status line (" + style + ")", async () => {
      html.classList.add("dark");
      if (style !== "floating") html.setAttribute("data-composer-style", style);
      await page.viewport(1000, 600);
      const host = document.createElement("div");
      host.style.cssText = "width:800px;margin:0";
      document.body.append(host);
      const root = createRoot(host);
      cleanup.push(() => { act(() => root.unmount()); host.remove(); });
      const banner = backgroundWorkBannerItem({
        threadId: ThreadId.make("t-6317"),
        tasks: [
          { taskId: "task-1", kind: "subagent", description: "build", childThreadId: ThreadId.make("c-1"), startedAt: "2026-12-17T10:00:00.000Z" },
          { taskId: "task-2", kind: "subagent", description: "review", childThreadId: ThreadId.make("c-2"), startedAt: "2026-12-17T10:01:00.000Z" },
        ],
        stopDisabled: false,
        stopping: false,
        onStop: async () => {},
        onOpenThread: () => {},
      })!;
      const render = (withBanner: boolean) => act(() => root.render(
        createElement(V1I18n, null, createElement(V1ThreadComposer, {
          variant: "bot",
          bannerDock: withBanner ? createElement(ComposerBannerStack, { items: [banner] }) : null,
          input: createElement("div", { style: { minHeight: 22 } }, "Message GOAT"),
          runtimeMode: "full-access",
          onRuntimeModeChange: () => {},
          picker: null,
          send: createElement("button", { type: "button", "aria-label": "Send" }, "↑"),
        })),
      ));
      const composer = () => host.querySelector("[data-goat2-composer]")!;
      const underline = () => {
        const body = composer().querySelector<HTMLElement>("[data-chat-composer-body]");
        if (!body) return false;
        const s = getComputedStyle(body);
        return parseFloat(s.borderBottomWidth) > 0 && s.borderBottomColor !== TRANSPARENT;
      };

      render(false);
      await frames();
      const bare = composerCard(composer());
      expect(bare, style + ": no box without a status line").not.toBeNull();
      expect(underline(), style + ": a bare underline under the input").toBe(false);

      render(true);
      await frames();
      expect(host.querySelector('[data-composer-banner-surface="attached"]')?.textContent).toContain("Waiting on 2 subagents");
      const attached = composerCard(composer());
      expect(attached, style + ": no box with a status line").not.toBeNull();
      expect(underline(), style + ": a bare underline under the input with a status line").toBe(false);
      // The same box in both states: same edges and height (the status line sits above it and pushes it down here,
      // where the test column is anchored to the top; the real composer is anchored to the bottom of the chat).
      expect(Math.abs(attached!.left - bare!.left)).toBeLessThanOrEqual(1);
      expect(Math.abs(attached!.right - bare!.right)).toBeLessThanOrEqual(1);
      expect(Math.abs(attached!.height - bare!.height)).toBeLessThanOrEqual(2);
    });
  }
});

const THREAD = "t-bot-6317";
const at = (s: number) => new Date(Date.UTC(2026, 11, 17, 3, 0, 0) + s * 1000).toISOString();
function conversation(): Array<Record<string, unknown>> {
  const lines: Array<Record<string, unknown>> = [];
  let seq = 1;
  for (let i = 0; i < 18; i++) {
    const run = "r-" + i;
    lines.push({ seq: seq++, at: at(seq), type: "input.accepted", inputId: "in-" + i, clientRequestId: "cr-" + i, from: { kind: "user" }, mode: "followup", text: "Question " + i });
    lines.push({ seq: seq++, at: at(seq), type: "run.started", runId: run, inputIds: ["in-" + i], generation: 1, engineRef: null });
    lines.push({ seq: seq++, at: at(seq), type: "item.completed", runId: run, engineLocator: null, item: makeItem(THREAD, run, "m-" + i, at(seq), { type: "assistant_message", messageId: "m-" + i, text: "Answer " + i + ". " + "The shards ran in parallel and the slowest one took most of the time. ".repeat(6), streaming: false }) });
    lines.push({ seq: seq++, at: at(seq), type: "run.finished", runId: run, outcome: "completed" });
  }
  return lines;
}

async function mountBotChat(width: number) {
  await page.viewport(width + 100, 800);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { "data-bot-chat-column": "", style: { width: width + "px", height: "720px", display: "flex", flexDirection: "column" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  const lines = conversation();
  act(() => {
    for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } });
  });
  const lane = () => mounted.host.querySelector<HTMLElement>('[data-message-id="m-17"]')?.closest<HTMLElement>(".chat-content-lane") ?? null;
  await vi.waitFor(() => expect(lane()).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(4);
  return { host: mounted.host, lane: () => lane()! };
}

describe("#6317 bot composer follows Chat width", () => {
  for (const [setting, rem] of [[null, 52], ["narrow", 40], ["wide", 72]] as const) {
    it("matches the answer column at Chat width " + (setting ?? "standard"), async () => {
      if (setting) html.setAttribute("data-chat-width", setting);
      const { host, lane } = await mountBotChat(1400);
      const stack = host.querySelector<HTMLElement>("[data-goat2-composer] [data-chat-composer-stack]")!;
      const composerBox = stack.getBoundingClientRect();
      const laneBox = lane().getBoundingClientRect();
      expect(laneBox.width).toBeCloseTo(rem * 16, 0);
      expect(composerBox.width, "composer " + composerBox.width + "px, answers " + laneBox.width + "px").toBeCloseTo(laneBox.width, 0);
    });
  }

  it("fills the column like the answers at Chat width full", async () => {
    html.setAttribute("data-chat-width", "full");
    const { host, lane } = await mountBotChat(1400);
    const stack = host.querySelector<HTMLElement>("[data-goat2-composer] [data-chat-composer-stack]")!;
    const composerBox = stack.getBoundingClientRect();
    const laneBox = lane().getBoundingClientRect();
    // Each side keeps its own gutter, so the edges may differ by a few px; the composer is no longer a 652px island.
    expect(composerBox.width, "composer " + composerBox.width + "px, answers " + laneBox.width + "px").toBeGreaterThan(laneBox.width - 8);
  });
});

describe("#6317 last answer does not fade at the end", () => {
  it("draws the bottom fade only while there is more conversation below", async () => {
    html.classList.add("dark");
    const { host } = await mountBotChat(1000);
    const viewport = host.querySelector<HTMLElement>("[data-goat2-timeline-root] [data-assistant-citation-viewport]")!;
    const scroller = viewport.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    const fade = () => {
      const after = getComputedStyle(viewport, "::after");
      return after.content !== "none" && after.display !== "none" && after.opacity !== "0" && parseFloat(after.height) > 0;
    };
    await vi.waitFor(() => expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(2), { timeout: 15000 });
    await frames(4);
    expect(fade(), "the last answer fades out while the chat is scrolled to the very end").toBe(false);

    // A real mouse wheel up into the history: now there is conversation below, and the fade says so.
    await userEvent.wheel(scroller, { delta: { y: -400 }, times: 3 });
    await vi.waitFor(() => expect(fade(), "no fade while more conversation sits below").toBe(true), { timeout: 5000 });

    // And back down to the very end: the last answer is crisp again.
    await userEvent.wheel(scroller, { delta: { y: 4000 }, times: 3 });
    await vi.waitFor(() => expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(2), { timeout: 5000 });
    await vi.waitFor(() => expect(fade(), "the fade stays after scrolling back to the end").toBe(false), { timeout: 5000 });
  });
});

