// GOAT 2 reading width (52rem / 832px) and rich block alignment (owner report 2026-12-07): Markdown tables, live-html
// visuals, chart-json cards and Mermaid diagrams start on the prose column's left edge at every width. A table frame may
// grow into the right gutter only when its columns need the room, and scrolls inside past that; visuals keep the column.
// The screen-level proof on the real thread view and bot chat is e2e/chat-rich-block-alignment.spec.ts.
import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import "../../../bot-home/botChatPolish.css";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import ChatMarkdown from "../../components/ChatMarkdown";
import { ComposerSurface } from "../../components/chat/ComposerSurface";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  document.documentElement.removeAttribute("data-chat-width");
  for (const cleanup of cleanups.splice(0)) cleanup();
});

async function mount(content: ReactNode): Promise<HTMLElement> {
  const host = document.createElement("div");
  host.style.cssText = "width: 100%; height: 100vh; display: flex; flex-direction: column; min-width: 0;";
  document.body.style.margin = "0";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new FakeHost(demoWorld(), {}), {
    outbox: memoryStorage(),
    cache: null,
    demo: "chat-rich-block-alignment",
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    host.remove();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }}>
        {content}
      </HostProvider>,
    );
  });
  await document.fonts.ready;
  return host;
}

const RICH_ASSISTANT_MARKDOWN = [
  "This is an ordinary prose paragraph that should stay within the comfortable reading column so long technical explanations remain effortless to scan on desktop monitors.",
  "",
  "| Module | Owner Lane | Target Surface | Verification Gate | Rollout Notes |",
  "|---|---|---|---|---|",
  "| Reading Width | lane-chat-wide-breakout | `apps/web/src/v1/seam/v1-entry.css` | Chromium 1440px & 640px | Raises comfortable default from 42rem to 52rem |",
  "| Rich Breakout | lane-chat-wide-breakout | Markdown tables, live-html, charts, Mermaid | Zero horizontal page overflow | Expands smoothly up to 78rem on wide monitors |",
  "",
  "```live-html",
  '<div class="card"><h3>Inline Visual</h3><p>Live visual card content</p></div>',
  "```",
  "",
  "```live-html wide",
  '<div class="card"><h3>Wide Visual</h3><p>Wide visual card content</p></div>',
  "```",
  "",
  "```chart-json",
  JSON.stringify({
    type: "bar",
    title: "Latency by Stage",
    data: [
      { label: "Parse", value: 12 },
      { label: "Layout", value: 18 },
      { label: "Paint", value: 9 },
    ],
  }),
  "```",
  "",
  "```mermaid",
  "flowchart LR",
  "  A[Timeline Root] --> B[Prose 52rem]",
  "  A --> C[Rich Breakout 78rem]",
  "```",
].join("\n");

const USER_TABLE_MARKDOWN = [
  "| Col A | Col B | Col C |",
  "|---|---|---|",
  "| One | Two | Three |",
].join("\n");

function TimelineHarness({
  botCalm = false,
  inRightPanel = false,
}: {
  readonly botCalm?: boolean;
  readonly inRightPanel?: boolean;
}) {
  const timeline = (
    <div
      data-goat2-timeline-root=""
      data-bot-calm-timeline={botCalm ? "" : undefined}
      className={
        botCalm
          ? "goat-bot-prose relative flex min-h-0 min-w-0 flex-1 flex-col"
          : "relative flex min-h-0 min-w-0 flex-1 flex-col"
      }
      style={{ width: "100%", minHeight: 0, flex: "1 1 0%" }}
    >
      <div
        className="messages-timeline-scroll h-full min-h-0 overflow-x-hidden overflow-y-auto"
        data-testid="timeline-scroll"
      >
        <div className="messages-timeline-row-frame">
          <div className="chat-content-lane overflow-x-clip" data-timeline-root="true" data-testid="assistant-lane">
            <div data-timeline-row-kind="message" data-message-role="assistant">
              <div className="relative min-w-0 px-1 py-0.5">
                <div data-thread-find-text="true">
                  <div data-assistant-citation-source="msg-1">
                    <ChatMarkdown
                      text={RICH_ASSISTANT_MARKDOWN}
                      cwd={undefined}
                      environmentId={GOAT2_ENVIRONMENT_ID}
                      isStreaming={false}
                    />
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
        <div className="messages-timeline-row-frame">
          <div className="chat-content-lane overflow-x-clip" data-timeline-root="true" data-testid="user-lane">
            <div data-timeline-row-kind="message" data-message-role="user">
              <div className="flex flex-col items-end">
                <div className="relative min-w-0 max-w-[70%] rounded-2xl bg-message px-4 py-2.5" data-testid="user-bubble">
                  <ChatMarkdown
                    text={USER_TABLE_MARKDOWN}
                    cwd={undefined}
                    environmentId={GOAT2_ENVIRONMENT_ID}
                    isStreaming={false}
                  />
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
      <div
        style={{
          paddingInline: "clamp(16px, 4.5cqi, 48px)",
          width: "100%",
          boxSizing: "border-box",
        }}
      >
        <ComposerSurface.Shell data-testid="composer-shell">
          <ComposerSurface.Host>Composer</ComposerSurface.Host>
        </ComposerSurface.Shell>
      </div>
    </div>
  );

  return (
    <V1Boundary style={{ display: "flex", flexDirection: "column", flex: "1 1 0%", minHeight: 0, width: "100%" }}>
      {inRightPanel ? (
        <div
          data-right-panel-surface-content=""
          style={{ display: "flex", flexDirection: "column", flex: "1 1 0%", minHeight: 0, width: "100%" }}
        >
          {timeline}
        </div>
      ) : (
        timeline
      )}
    </V1Boundary>
  );
}

type Rect = { name: string; left: number; right: number; width: number };
const rectOf = (name: string, el: Element): Rect => {
  const r = el.getBoundingClientRect();
  return { name, left: r.left, right: r.right, width: r.width };
};

function richBlocks(lane: HTMLElement): { table: Rect; visuals: Rect[] } {
  const frame = lane.querySelector<HTMLElement>(".chat-markdown-table-container")!;
  return {
    table: rectOf("table", frame),
    visuals: [
      rectOf("live-html inline", lane.querySelector('[data-live-visual][data-visual-mode="inline"]')!),
      rectOf("live-html wide", lane.querySelector('[data-live-visual][data-visual-mode="wide"]')!),
      rectOf("chart-json", lane.querySelector('[data-chart-json="true"]')!),
      rectOf("mermaid", lane.querySelector('[data-language="mermaid"]')!),
    ],
  };
}

function expectNoSidewaysOverflow(scroller: HTMLElement) {
  expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
  expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(document.documentElement.clientWidth + 1);
}

async function rendered(host: HTMLElement) {
  await expect.poll(() => host.querySelector(".chat-markdown-table-container")).not.toBeNull();
  await expect.poll(() => host.querySelector('[data-live-visual][data-visual-mode="inline"]')).not.toBeNull();
  await expect.poll(() => host.querySelector('[data-live-visual][data-visual-mode="wide"]')).not.toBeNull();
  await expect.poll(() => host.querySelector('[data-chart-json="true"]')).not.toBeNull();
  await expect.poll(() => host.querySelector('[data-language="mermaid"]')).not.toBeNull();
}

describe("GOAT 2 chat reading width & rich block alignment", () => {
  it("keeps 52rem (832px) prose & composer at 1440px with every rich block on the prose edge and 0 horizontal overflow", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness />);
    await rendered(host);

    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const prose = rectOf("prose", lane.querySelector(".chat-markdown > p")!);
    const composer = host.querySelector<HTMLElement>('[data-testid="composer-shell"]')!;
    const userBubble = host.querySelector<HTMLElement>('[data-testid="user-bubble"]')!;
    const userTable = userBubble.querySelector<HTMLElement>(".chat-markdown-table-container")!;

    expect(Math.round(lane.getBoundingClientRect().width)).toBe(832);
    expect(prose.width).toBeLessThanOrEqual(832.5);
    expect(prose.width).toBeGreaterThanOrEqual(820);
    expect(Math.round(composer.getBoundingClientRect().width)).toBe(832);

    const { table, visuals } = richBlocks(lane);
    for (const block of [table, ...visuals]) {
      expect(Math.abs(block.left - prose.left), block.name + " starts on the prose edge").toBeLessThanOrEqual(1);
    }
    for (const visual of visuals) {
      expect(visual.width, visual.name + " keeps the column width").toBeLessThanOrEqual(prose.width + 1);
    }
    // The five-column table is wider than the column: its frame never falls short of the column, may use the right
    // gutter (at most half the spare width of the 1440px pane) and stays inside the timeline.
    expect(table.width).toBeGreaterThanOrEqual(prose.width - 1);
    expect(table.right).toBeLessThanOrEqual(lane.getBoundingClientRect().right + (scroller.clientWidth - 832) / 2 + 1);

    // User bubble tables stay inside the user bubble.
    expect(userTable.getBoundingClientRect().width).toBeLessThanOrEqual(userBubble.getBoundingClientRect().width + 0.5);
    expectNoSidewaysOverflow(scroller);
  });

  it("keeps every rich block inside a narrow 640px viewport with 0 horizontal overflow", async () => {
    await page.viewport(640, 800);
    const host = await mount(<TimelineHarness />);
    await rendered(host);

    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const prose = rectOf("prose", lane.querySelector(".chat-markdown > p")!);
    const { table, visuals } = richBlocks(lane);
    for (const block of [table, ...visuals]) {
      expect(Math.abs(block.left - prose.left), block.name + " starts on the prose edge at 640px").toBeLessThanOrEqual(1);
      expect(block.width, block.name + " fits the column at 640px").toBeLessThanOrEqual(prose.width + 1);
    }
    expectNoSidewaysOverflow(scroller);
  });

  it("keeps rich blocks flush at the column inside [data-right-panel-surface-content] even when wide", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness inRightPanel />);
    await rendered(host);

    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const prose = rectOf("prose", lane.querySelector(".chat-markdown > p")!);
    const { table, visuals } = richBlocks(lane);
    for (const block of [table, ...visuals]) {
      expect(Math.abs(block.left - prose.left), block.name + " starts on the prose edge").toBeLessThanOrEqual(1);
      expect(block.width, block.name + " fits the column").toBeLessThanOrEqual(prose.width + 1);
    }
    expectNoSidewaysOverflow(host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!);
  });

  it("widens the column and its rich blocks together for data-chat-width='wide' and 'full', including bot calm timelines", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness botCalm />);
    await rendered(host);
    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const composer = host.querySelector<HTMLElement>('[data-testid="composer-shell"]')!;

    const check = (label: string) => {
      const prose = rectOf("prose", lane.querySelector(".chat-markdown > p")!);
      const { table, visuals } = richBlocks(lane);
      for (const block of [table, ...visuals]) {
        expect(Math.abs(block.left - prose.left), label + ": " + block.name + " starts on the prose edge").toBeLessThanOrEqual(1);
        // Bot replies have no gutter to lend: every block, tables included, keeps the column.
        expect(block.width, label + ": " + block.name + " fits the column").toBeLessThanOrEqual(prose.width + 1);
      }
      expectNoSidewaysOverflow(scroller);
      return table.width;
    };

    expect(Math.round(lane.getBoundingClientRect().width)).toBe(832);
    expect(Math.round(composer.getBoundingClientRect().width)).toBe(832);
    const comfortableTable = check("comfortable");

    document.documentElement.setAttribute("data-chat-width", "wide");
    await expect.poll(() => Math.round(lane.getBoundingClientRect().width)).toBe(1152);
    expect(Math.round(composer.getBoundingClientRect().width)).toBe(1152);
    expect(check("wide")).toBeGreaterThan(comfortableTable + 200);

    document.documentElement.setAttribute("data-chat-width", "full");
    await expect.poll(() => lane.getBoundingClientRect().width).toBeGreaterThan(1300);
    expect(check("full")).toBeGreaterThan(1200);
  });
});
