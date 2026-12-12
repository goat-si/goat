// @vitest-environment jsdom
// Red-first test suite for Neon Bot Chat UX & monochrome SVG chips upgrade:
// - Shared BotSvgChips primitives & crisp 1.75-stroke monochrome SVGs (zero emoji, zero gradients, zero side accents, zero icon tiles)
// - Calm Dot-inspired BotEmptyState with 56px hero face, UX-STATE-01 guard (hidden while loading or offline), role-aware
//   Main vs Member starter chips, and draft seeding that never overwrites existing user text
// - Upgraded Table Copy, Document Preview/Viewer meta chips, Reply chip, BotModelDock 16px state glyphs, and Confirmed Execution SVG micro-chips
import * as fs from "node:fs";
import * as path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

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
        scrollToEnd: () => {},
        scrollToIndex: () => {},
        scrollToOffset: () => {},
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h(
      "div",
      { className: props.className, "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { HostFrame, ThreadCard } from "../host/wire.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";
import { isBotChatEmpty, seedEmptyDraft } from "./BotEmptyState.tsx";
import { BotLiveStatusFooter } from "./BotLiveStatusFooter.tsx";
import {
  BotActionChip,
  BotMetaChip,
  CodeTaskGlyph,
  DocumentGlyph,
  FallbackChipGlyph,
  MachineChipGlyph,
  ModelChipGlyph,
  PlanGlyph,
  ResearchGlyph,
  RoutineGlyph,
  StatusAlertGlyph,
  StatusCheckingGlyph,
  TableGlyph,
} from "./BotSvgChips.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-ux-1";
describe("bot home typography", () => {
  it("uses the shared sans font and gives pinned names room for CJK text", () => {
    for (const file of ["botHome.css", "botChatPolish.css", "../slot-features/bot-inspector/BotOverviewRoutines.tsx", "../slot-features/bot-inspector/BotOverviewTasks.tsx", "BotChatPolish.tsx"]) {
      const source = fs.readFileSync(path.join(__dirname, file), "utf8");
      expect(source).toContain("var(--font-sans)");
      if (file.endsWith(".css")) {
        for (const declaration of source.matchAll(/font-family:\s*([^;]+);/g)) {
          expect(declaration[1]?.trim()).toBe("var(--font-sans)");
        }
      }
    }
    const css = fs.readFileSync(path.join(__dirname, "botHome.css"), "utf8");
    expect(css).toMatch(/\.bh-tile-name\s*\{[^}]*line-height:\s*1\.5\s*;/s);
  });
});
const AT = (s: number) => new Date(Date.UTC(2026, 11, 5, 9, 0, s)).toISOString();
let teardown: Array<() => void> = [];
let writeText: ReturnType<typeof vi.fn>;

const origRangeGetClientRects = Range.prototype.getClientRects;
const origRangeGetBoundingClientRect = Range.prototype.getBoundingClientRect;

beforeAll(() => {
  const zeroRect = () =>
    typeof DOMRect !== "undefined"
      ? new DOMRect(0, 0, 0, 0)
      : ({ x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, toJSON: () => ({}) } as DOMRect);
  Range.prototype.getClientRects = (() => [zeroRect()]) as unknown as Range["getClientRects"];
  Range.prototype.getBoundingClientRect = zeroRect as unknown as Range["getBoundingClientRect"];
});

afterAll(() => {
  Range.prototype.getClientRects = origRangeGetClientRects;
  Range.prototype.getBoundingClientRect = origRangeGetBoundingClientRect;
});

beforeEach(() => {
  window.localStorage.clear();
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    for (let i = 0; i < 4; i++) {
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
  });
}

function mountNode(node: React.ReactElement) {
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

function pasteInto(textbox: HTMLElement, text: string) {
  const ev = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(ev, "clipboardData", {
    value: { getData: (t: string) => (t === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
  });
  act(() => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    textbox.dispatchEvent(ev);
  });
}

async function openEmptyBotChat(
  patch: Partial<ThreadCard> = {},
  opts: { catchUp?: boolean; purpose?: string; role?: "main" | "member"; name?: string } = {},
) {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD, patch);
  const { transport, client } = connectedClient(card);
  const rowData = {
    ...botRow(card),
    ...(card.botId ? { botId: card.botId } : {}),
    ...(opts.purpose !== undefined ? { purpose: opts.purpose } : {}),
    ...(opts.role !== undefined ? { role: opts.role } : {}),
    ...(opts.name !== undefined ? { name: opts.name } : {}),
  };
  const mounted = mountWithHost(client, createElement(BotChat, { bot: rowData, onOpenTask: vi.fn() }));
  teardown.push(() => {
    mounted.unmount();
    client.close();
  });
  if (opts.catchUp !== false) {
    act(() => {
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 0 } } as HostFrame);
    });
    await flush();
  }
  return { transport, client, host: mounted.host };
}

describe("BotSvgChips monochrome SVG system", () => {
  it("renders crisp 1.75-stroke 14-16px monochrome SVGs with aria-hidden and zero emoji", () => {
    const host = mountNode(
      <div>
        <ResearchGlyph />
        <PlanGlyph />
        <RoutineGlyph />
        <CodeTaskGlyph />
        <TableGlyph />
        <DocumentGlyph />
        <ModelChipGlyph />
        <MachineChipGlyph />
        <FallbackChipGlyph />
        <StatusCheckingGlyph />
        <StatusAlertGlyph />
      </div>,
    );
    const svgs = [...host.querySelectorAll("svg")];
    expect(svgs.length).toBe(11);
    for (const svg of svgs) {
      expect(svg.getAttribute("viewBox")).toBe("0 0 24 24");
      expect(svg.getAttribute("fill")).toBe("none");
      expect(svg.getAttribute("stroke")).toBe("currentColor");
      expect(svg.getAttribute("stroke-width")).toBe("1.75");
      expect(svg.getAttribute("stroke-linecap")).toBe("round");
      expect(svg.getAttribute("stroke-linejoin")).toBe("round");
      expect(svg.getAttribute("aria-hidden")).toBe("true");
      const width = Number(svg.getAttribute("width"));
      expect(width).toBeGreaterThanOrEqual(14);
      expect(width).toBeLessThanOrEqual(16);
    }
    expect(host.textContent).toBe("");
  });

  it("renders neutral BotActionChip and BotMetaChip without side-accent borders or gradients", () => {
    const onClick = vi.fn();
    const host = mountNode(
      <div>
        <BotActionChip variant="outline" icon={<TableGlyph />} onClick={onClick}>Copy table</BotActionChip>
        <BotMetaChip kind="machine" icon={<MachineChipGlyph />}>mac-studio</BotMetaChip>
      </div>,
    );
    const button = host.querySelector<HTMLButtonElement>("button.bot-svg-chip");
    expect(button?.getAttribute("type")).toBe("button");
    expect(button?.getAttribute("data-variant")).toBe("outline");
    expect(button?.style.borderLeft).toBe("");
    expect(button?.style.backgroundImage).toBe("");
    act(() => button?.click());
    expect(onClick).toHaveBeenCalledTimes(1);

    const meta = host.querySelector<HTMLElement>('[data-bot-meta-chip="machine"]');
    expect(meta?.textContent).toBe("mac-studio");
    expect(meta?.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });
});

describe("BotEmptyState UX-STATE-01, role-aware starters & non-overwrite draft seeding", () => {
  it("drops the busy footer while the host is unreachable (the status banner says so)", async () => {
    const { transport, client } = connectedClient(makeBotCard(THREAD));
    const mounted = mountWithHost(client, <BotLiveStatusFooter awaitingUser={false} running hasActiveTool={false} hasStreamedAssistantText={false} />);
    teardown.push(() => { mounted.unmount(); client.close(); });
    expect(mounted.host.querySelector("[data-bot-typing-dot]")).not.toBeNull();
    for (const state of ["connecting", "closed"] as const) {
      act(() => transport.setState(state));
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)); });
      expect(mounted.host.querySelector("[data-bot-typing-dot]"), state).toBeNull();
      expect(mounted.host.querySelector(".bot-live-status"), state).toBeNull();
    }
  });
  it("isBotChatEmpty never mistakes loading, offline, or errored threads for empty", () => {
    const base = {
      hasThread: true,
      caughtUp: true,
      loadingOlder: false,
      hasOlder: false,
      subscriptionError: null,
      hasVisibleActivity: false,
      running: false,
      starting: false,
      outboxCount: 0,
      pendingCount: 0,
      openRequestCount: 0,
      connected: true,
      everConnected: true,
      threadEntryCount: 0,
    };
    expect(isBotChatEmpty(base)).toBe(true);
    expect(isBotChatEmpty({ ...base, connected: false })).toBe(false);
    expect(isBotChatEmpty({ ...base, caughtUp: false })).toBe(false);
    expect(isBotChatEmpty({ ...base, loadingOlder: true })).toBe(false);
    expect(isBotChatEmpty({ ...base, hasOlder: true })).toBe(false);
    expect(isBotChatEmpty({ ...base, subscriptionError: "offline" })).toBe(false);
    expect(isBotChatEmpty({ ...base, hasVisibleActivity: true })).toBe(false);
    expect(isBotChatEmpty({ ...base, running: true })).toBe(false);
    expect(isBotChatEmpty({ ...base, outboxCount: 1 })).toBe(false);
    expect(isBotChatEmpty({ ...base, hasThread: false, connected: false, everConnected: false })).toBe(false);
    expect(isBotChatEmpty({ ...base, hasThread: false, connected: true, everConnected: true })).toBe(true);
  });

  it("seedEmptyDraft fills an empty draft and preserves existing user text untouched", () => {
    expect(seedEmptyDraft("", "Starter prompt")).toBe("Starter prompt");
    expect(seedEmptyDraft("   \n ", "Starter prompt")).toBe("Starter prompt");
    expect(seedEmptyDraft("My custom note", "Starter prompt")).toBe("My custom note");
  });

  it("stays hidden while loading, renders role-aware Main starters, and never overwrites existing draft text", async () => {
    const { transport, host } = await openEmptyBotChat({}, { catchUp: false, purpose: "Daily research and planning partner" });
    // UX-STATE-01: before thread_caught_up, never show empty state as loading.
    expect(host.querySelector("[data-bot-empty-state]")).toBeNull();

    act(() => {
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 0 } } as HostFrame);
    });
    await flush();

    const empty = host.querySelector<HTMLElement>("[data-bot-empty-state]");
    expect(empty).not.toBeNull();
    expect(empty?.getAttribute("data-bot-role")).toBe("main");
    expect(empty?.textContent).toContain("What can GOAT help with?");
    expect(empty?.textContent).toContain("Daily research and planning partner");

    const chips = [...empty!.querySelectorAll<HTMLButtonElement>("button[data-bot-starter-chip]")];
    expect(chips.map((c) => c.getAttribute("data-bot-starter-chip"))).toEqual(["summarize", "plan", "routine", "code"]);
    for (const chip of chips) {
      expect(chip.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
      expect(chip.querySelector("svg")?.getAttribute("stroke")).toBe("currentColor");
    }

    // Existing user draft text is NEVER overwritten when clicking a starter chip.
    const textbox = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    pasteInto(textbox, "Keep my existing draft");
    await flush();
    act(() => chips[1]!.click());
    await flush();
    expect(textbox.textContent?.trim()).toBe("Keep my existing draft");
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);

    // Once a bot reply arrives, the empty state disappears.
    act(() => emitAssistant(transport, THREAD, 1, "m-1", "Here is your summary."));
    await flush();
    expect(host.querySelector("[data-bot-empty-state]")).toBeNull();
  });

  it("renders Member-specific starter chips that populate an empty draft cleanly", async () => {
    const { transport, host } = await openEmptyBotChat(
      { botId: "scout", title: "Scout" },
      { role: "member", name: "Scout", purpose: "Tracks open issues" },
    );
    const empty = host.querySelector<HTMLElement>("[data-bot-empty-state]");
    expect(empty?.getAttribute("data-bot-role")).toBe("member");
    expect(empty?.textContent).toContain("What can Scout help with?");
    const chips = [...empty!.querySelectorAll<HTMLButtonElement>("button[data-bot-starter-chip]")];
    expect(chips.map((c) => c.getAttribute("data-bot-starter-chip"))).toEqual([
      "member-task",
      "member-status",
      "member-routine",
      "member-brief",
    ]);

    act(() => chips[0]!.click());
    await flush();
    const textbox = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    expect(textbox.textContent).toContain("Scout");
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);

    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
  });

  it("disables starter chips when the bot is fenced", async () => {
    const { host } = await openEmptyBotChat({ fenced: { reason: "log_write_failed", at: AT(1) } });
    const chips = [...host.querySelectorAll<HTMLButtonElement>("button[data-bot-starter-chip]")];
    expect(chips.length).toBe(4);
    expect(chips.every((chip) => chip.disabled)).toBe(true);
  });
});

describe("Upgraded Table, Document, ModelDock state glyphs, and Confirmed Execution SVG chips", () => {
  // Long answers fold by default (owner 2026-12-09); these tests set nothing and rely on that default.
  const TABLE = "| Name | Count |\n| --- | --- |\n| alpha | 12 |\n| beta | 34 |";
  const section = (title: string) => "## " + title + "\n\n" + "This section explains the finding in clear detail. ".repeat(6) + "\n\n";
  const DOC = "# Quarterly report\n\n" + section("Summary") + TABLE + "\n\n" + section("Next steps");

  it("renders TableGlyph on Copy table, no document card under a long structured answer, and SVG micro-chips on ReplyExecutionCaption", async () => {
    const { transport, host } = await openEmptyBotChat();
    const subId = threadSubId(transport);
    act(() => {
      const events = [
        { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Report", clientRequestId: "c1" },
        { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null },
        {
          type: "run.accepted",
          runId: "r-1",
          engineTurnRef: "turn-1",
          actualExecution: {
            requested: { instanceId: "codex", model: "gpt-5-pro" },
            provider: { status: "confirmed", value: "codex" },
            model: { status: "unknown" },
            options: { status: "unknown" },
            machine: { status: "confirmed", value: "n-studio" },
            fallbackReason: { kind: "approved_fallback", defaultSelection: { instanceId: "codex", model: "gpt-5" } },
          },
        },
        { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(THREAD, "r-1", "msg-doc", AT(4), { type: "assistant_message", messageId: "msg-doc", text: DOC, streaming: false }) },
        { type: "run.finished", runId: "r-1", outcome: "completed" },
      ];
      events.forEach((ev, i) => {
        transport.emit({ type: "thread_event", subId, threadId: THREAD, line: makeLine(i + 1, AT(i + 1), ev as never) } as HostFrame);
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: events.length } } as HostFrame);
    });
    await flush();

    // Table copy chip uses TableGlyph before copy and CheckGlyph after.
    const tableBtn = host.querySelector<HTMLButtonElement>("button[data-bot-table-copy]");
    expect(tableBtn?.querySelector('[data-bot-icon="table"]')).not.toBeNull();
    await act(async () => {
      tableBtn?.click();
      await Promise.resolve();
    });
    expect(tableBtn?.querySelector('[data-bot-icon="check"]')).not.toBeNull();

    // A long structured answer stays in its bubble (folded with Show more); no document card repeats it below.
    expect(host.querySelector("[data-bot-doc-card]")).toBeNull();
    expect(host.querySelector("button[data-bot-fold-toggle]")?.textContent).toContain("Show more");

    // Confirmed execution caption renders crisp SVG micro-chips for confirmed facts only, never fabricating unknown model.
    const caption = host.querySelector<HTMLElement>("[data-reply-execution]");
    expect(caption?.textContent).toBe("codex · n-studio · Backup model");
    expect(caption?.textContent).not.toContain("gpt-5-pro");
    expect(caption?.querySelector('[data-execution-chip="provider"] [data-bot-icon="model"]')).not.toBeNull();
    expect(caption?.querySelector('[data-execution-chip="machine"] [data-bot-icon="machine"]')).not.toBeNull();
    expect(caption?.querySelector('[data-execution-chip="fallback"] [data-bot-icon="fallback"]')).not.toBeNull();
  });

  it("renders leading 16px state glyphs in BotModelDock without tinted icon-tile boxes", async () => {
    const { transport, host } = await openEmptyBotChat();
    const subId = threadSubId(transport);
    act(() => {
      const events = [
        { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Check", clientRequestId: "c1" },
        { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null },
        { type: "request.opened", requestId: "rq-1", runId: "r-1", itemId: null, kind: "resend", summary: "Model refused", context: null, options: null, recommended: null, item: null, origin: null, expiresAt: null, secret: null, handoff: null },
        { type: "run.finished", runId: "r-1", outcome: "failed", reason: "model refused", modelUnavailable: { reason: "unauthenticated", selection: { instanceId: "codex", model: "gpt-5" } } },
      ];
      events.forEach((ev, i) => {
        transport.emit({ type: "thread_event", subId, threadId: THREAD, line: makeLine(i + 1, AT(i + 1), ev as never) } as HostFrame);
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: events.length } } as HostFrame);
    });
    await flush();
    const iconWrap = host.querySelector<HTMLElement>("[data-bot-model-dock] [data-model-dock-icon]");
    expect(iconWrap?.style.backgroundColor).toBe("");
    const svg = iconWrap?.querySelector<SVGSVGElement>('svg[data-bot-icon="status-alert"]');
    expect(svg?.getAttribute("width")).toBe("16");
    expect(svg?.getAttribute("stroke-width")).toBe("1.75");
  });
});

describe("botChatPolish.css $dev-design invariants", () => {
  it("uses neutral controls, #0169CC focus ring, reduced-motion guard, zero gradients, zero side accents, and zero tinted icon-tile boxes", () => {
    const css = fs.readFileSync(path.join(__dirname, "botChatPolish.css"), "utf8");
    expect(css).not.toMatch(/linear-gradient|radial-gradient|conic-gradient/i);
    expect(css).not.toMatch(/border-(left|right|inline-start|inline-end)(-width|-color)?\s*:/i);
    expect(css).toContain("var(--goat2-focus-ring, #0169CC)");
    expect(css).toContain("prefers-reduced-motion: reduce");
    // FE-ICON-TILE-01: no tinted background boxes on inline icon holders
    expect(css).toMatch(/\.bot-starter-icon\s*\{[^}]*background:\s*transparent;/s);
  });
});
