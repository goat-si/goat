// @vitest-environment jsdom
// Active Work live pill (Bot Chat): one quiet pill, next to the bot's own live status, naming the workers the bot left
// running. Hidden at 0, while the conversation waits on the person, and while the composer's background-work banner
// already lists the same work (the bot is idle), so the chat never shows the workers twice.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { ThreadCard } from "../host/wire.ts";
import { BotLiveStatusFooter } from "./BotLiveStatusFooter.tsx";
import { botActiveWorkItems, type BotActiveWorkItem } from "./botActiveWork.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const origRangeRect = Range.prototype.getBoundingClientRect;
const origRangeRects = Range.prototype.getClientRects;

let teardown: Array<() => void> = [];
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  Range.prototype.getBoundingClientRect ??= (() => new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  Range.prototype.getClientRects ??= (() => []) as unknown as Range["getClientRects"];
});
afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  Range.prototype.getBoundingClientRect = origRangeRect;
  Range.prototype.getClientRects = origRangeRects;
  act(() => setWebLocaleForTest("en"));
});

function render(node: ReactNode) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  teardown.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

const worker = (id: string, title: string, patch: Record<string, unknown> = {}): ThreadCard =>
  makeBotCard(id, { kind: "thread", botId: null, title, parent: { threadId: "t-bot" }, status: "running", activeRunId: "r-" + id, ...patch } as unknown as Partial<ThreadCard>);

const idle = { awaitingUser: false, running: false, hasActiveTool: false, hasStreamedAssistantText: false };
const pill = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("button[data-bot-active-work]");

describe("botActiveWorkItems", () => {
  it("keeps only running workers, keyed by store key, newest first as the Tasks list orders them", () => {
    const remote = worker("t-r", "Deploy", { machine: { nodeId: "n1", name: "mini" } });
    const items = botActiveWorkItems([
      worker("t-a", "Build APK"),
      worker("t-done", "Old", { status: "done", activeRunId: null }),
      worker("t-q", "Later", { status: "queued", activeRunId: null }),
      worker("t-gone", "Archived", { archivedAt: "2026-11-30T00:00:00Z" }),
      remote,
    ]);
    expect(items.map((i) => i.title)).toEqual(["Build APK", "Deploy"]);
    expect(items[0]?.key).toBe("t-a");
    expect(items[1]?.key).not.toBe("t-r");
    expect(items[1]?.key).toContain("t-r");
  });

  it("is empty with no running worker", () => {
    expect(botActiveWorkItems([])).toEqual([]);
    expect(botActiveWorkItems([worker("t-d", "Done", { status: "done", activeRunId: null })])).toEqual([]);
  });

  it("counts a running Slack conversation as background work and marks it as Slack (owner 2026-12-10)", () => {
    const items = botActiveWorkItems([
      worker("t-a", "Build APK"),
      worker("thr_slack_ab12", "Slack: deploy status?", { kind: "bot" }),
      worker("thr_slack_done", "Slack: hi", { kind: "bot", status: "done", activeRunId: null }),
    ]);
    expect(items.map((i) => [i.title, i.slack])).toEqual([["Build APK", false], ["Slack: deploy status?", true]]);
  });
});

describe("Active Work pill in the live status footer", () => {
  const one: BotActiveWorkItem[] = [{ key: "t-a", title: "Build APK", slack: false }];
  const two: BotActiveWorkItem[] = [{ key: "t-a", title: "Build APK", slack: false }, { key: "n1:t-b", title: "Write release notes", slack: false }];

  it("marks a Slack conversation with Slack's logo on the pill and in the picker", () => {
    const slack: BotActiveWorkItem[] = [{ key: "thr_slack_ab12", title: "Slack: deploy status?", slack: true }, { key: "t-a", title: "Build APK", slack: false }];
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: slack, onOpenTask: vi.fn() }));
    const button = pill(host);
    expect(button?.textContent).toBe("2 tasks running · Slack: deploy status? +1");
    expect(button?.querySelector("[data-slack-logo]")).not.toBeNull();
    act(() => button?.click());
    const rows = [...host.querySelectorAll<HTMLButtonElement>("[data-bot-active-work-picker] button[data-bot-active-work-item]")];
    expect(rows.map((r) => r.querySelector("[data-slack-logo]") !== null)).toEqual([true, false]);
  });

  it("is hidden with no active work", () => {
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: [], onOpenTask: vi.fn() }));
    expect(pill(host)).toBeNull();
    expect(host.textContent).toBe("");
  });

  it("shows one task with its title and opens that worker in one tap", () => {
    const onOpenTask = vi.fn();
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: one, onOpenTask }));
    const button = pill(host);
    expect(button?.textContent).toBe("1 task running · Build APK");
    expect(button?.getAttribute("aria-label")).toBe("Open running task Build APK");
    expect(button?.querySelector("[data-bot-active-work-dot]")).not.toBeNull();
    act(() => button?.click());
    expect(onOpenTask).toHaveBeenCalledWith("t-a");
  });

  it("sums several tasks as +N and opens a compact picker that jumps to the chosen worker", () => {
    const onOpenTask = vi.fn();
    const onOpenWork = vi.fn();
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: two, onOpenTask, onOpenWork }));
    const button = pill(host);
    expect(button?.textContent).toBe("2 tasks running · Build APK +1");
    expect(button?.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelector("[data-bot-active-work-picker]")).toBeNull();
    act(() => button?.click());
    expect(onOpenTask).not.toHaveBeenCalled();
    expect(button?.getAttribute("aria-expanded")).toBe("true");
    const rows = [...host.querySelectorAll<HTMLButtonElement>("[data-bot-active-work-picker] button[data-bot-active-work-item]")];
    expect(rows.map((r) => r.textContent)).toEqual(["Build APK", "Write release notes"]);
    act(() => rows[1]?.click());
    expect(onOpenTask).toHaveBeenCalledWith("n1:t-b");
    expect(host.querySelector("[data-bot-active-work-picker]")).toBeNull();
    act(() => button?.click());
    act(() => host.querySelector<HTMLButtonElement>("[data-bot-active-work-all]")?.click());
    expect(onOpenWork).toHaveBeenCalledTimes(1);
  });

  it("closes the picker with Escape and returns focus to the pill", () => {
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: two, onOpenTask: vi.fn() }));
    const button = pill(host)!;
    act(() => button.click());
    const picker = host.querySelector<HTMLElement>("[data-bot-active-work-picker]")!;
    act(() => picker.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(host.querySelector("[data-bot-active-work-picker]")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("sits beside the bot's own Thinking line while its turn runs", () => {
    const host = render(createElement(BotLiveStatusFooter, { ...idle, running: true, activeWork: one, onOpenTask: vi.fn() }));
    expect(host.querySelector('[data-bot-live-status="thinking"]')).not.toBeNull();
    expect(pill(host)?.textContent).toBe("1 task running · Build APK");
  });

  it("stays out of the way while the right sidebar is open, the composer banner lists the work, the person is asked, or the bot is fenced", () => {
    for (const extra of [{ rightPanelOpen: true }, { composerShowsBackgroundWork: true }, { awaitingUser: true }, { fenced: true }]) {
      const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: one, onOpenTask: vi.fn(), ...extra }));
      expect(pill(host)).toBeNull();
    }
  });

  it("holds the pulse still under reduced motion", () => {
    const orig = window.matchMedia;
    window.matchMedia = ((query: string) => ({ matches: query.includes("reduce"), media: query, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
    teardown.push(() => { window.matchMedia = orig; });
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: one, onOpenTask: vi.fn() }));
    expect(pill(host)?.getAttribute("data-reduced-motion")).toBe("true");
  });

  it("speaks Korean", () => {
    act(() => setWebLocaleForTest("ko"));
    const host = render(createElement(BotLiveStatusFooter, { ...idle, activeWork: two, onOpenTask: vi.fn() }));
    expect(pill(host)?.textContent).toBe("작업 2개 진행 중 · Build APK +1");
  });
});

describe("Active Work pill in Bot Chat", () => {
  async function openChat(workers: ThreadCard[]) {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard("t-bot");
    const { transport, client } = connectedClient(card);
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    for (const w of workers) act(() => transport.emit({ type: "card_changed", subId: cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "", card: w }));
    const onOpenTask = vi.fn();
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask, onOpenWork: vi.fn() }));
    teardown.push(mounted.unmount);
    emitAssistant(transport, "t-bot", 1, "m1", "On it");
    return { transport, host: mounted.host, onOpenTask };
  }

  it("shows nothing with no running worker", async () => {
    const { host } = await openChat([]);
    expect(pill(host)).toBeNull();
  });

  it("while the bot's own turn runs, names its running worker once and opens it", async () => {
    const { transport, host, onOpenTask } = await openChat([worker("t-w", "Build APK")]);
    act(() => {
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: "t-bot", line: { v: 1, seq: 2, at: "2026-11-30T00:00:02Z", type: "run.started", runId: "r-bot", inputIds: ["i-1"], generation: 1, engineRef: null } as never });
    });
    expect(pill(host)?.textContent).toBe("1 task running · Build APK");
    expect(host.textContent?.split("Build APK").length).toBe(2);
    act(() => pill(host)?.click());
    expect(onOpenTask).toHaveBeenCalledWith("t-w");
  });

  it("while the bot is idle, leaves the worker to the composer banner (no second listing)", async () => {
    const { host } = await openChat([worker("t-w", "Build APK")]);
    expect(pill(host)).toBeNull();
    expect(host.textContent?.split("Build APK").length).toBe(2);
  });
});

