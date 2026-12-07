// Regression test for GOAT 2 default reading width (52rem / 832px) and responsive wide-viewport
// breakout for Markdown tables, live-html visuals, chart-json cards, and Mermaid diagrams.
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
    demo: "chat-wide-breakout",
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

describe("GOAT 2 chat reading width & responsive rich-block breakout", () => {
  it("renders 52rem (832px) prose & composer while breaking out tables, live-html, charts, and Mermaid at 1440px with 0 horizontal overflow", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness />);

    await expect.poll(() => host.querySelector(".chat-markdown-table-container")).not.toBeNull();
    await expect.poll(() => host.querySelector('[data-live-visual][data-visual-mode="inline"]')).not.toBeNull();
    await expect.poll(() => host.querySelector('[data-live-visual][data-visual-mode="wide"]')).not.toBeNull();
    await expect.poll(() => host.querySelector('[data-chart-json="true"]')).not.toBeNull();
    await expect.poll(() => host.querySelector('[data-language="mermaid"]')).not.toBeNull();

    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const prose = lane.querySelector<HTMLElement>(".chat-markdown > p")!;
    const tableContainer = lane.querySelector<HTMLElement>(".chat-markdown-table-container")!;
    const inlineVisual = lane.querySelector<HTMLElement>('[data-live-visual][data-visual-mode="inline"]')!;
    const wideVisual = lane.querySelector<HTMLElement>('[data-live-visual][data-visual-mode="wide"]')!;
    const chartCard = lane.querySelector<HTMLElement>('[data-chart-json="true"]')!;
    const mermaidBlock = lane.querySelector<HTMLElement>('[data-language="mermaid"]')!;
    const composer = host.querySelector<HTMLElement>('[data-testid="composer-shell"]')!;
    const userBubble = host.querySelector<HTMLElement>('[data-testid="user-bubble"]')!;
    const userTable = userBubble.querySelector<HTMLElement>(".chat-markdown-table-container")!;

    // Default ("comfortable"): 52rem = 832px reading column & composer.
    const laneRect = lane.getBoundingClientRect();
    const proseRect = prose.getBoundingClientRect();
    const composerRect = composer.getBoundingClientRect();
    expect(Math.round(laneRect.width)).toBe(832);
    expect(proseRect.width).toBeLessThanOrEqual(832.5);
    expect(proseRect.width).toBeGreaterThanOrEqual(820);
    expect(Math.round(composerRect.width)).toBe(832);

    // Rich blocks expand symmetrically well beyond 832px (up to 78rem = 1248px at 1440px).
    const scrollerRect = scroller.getBoundingClientRect();
    for (const [name, el] of [
      ["table", tableContainer],
      ["live-html inline", inlineVisual],
      ["live-html wide", wideVisual],
      ["chart-json", chartCard],
      ["mermaid", mermaidBlock],
    ] as const) {
      const rect = el.getBoundingClientRect();
      expect(rect.width, `${name} should expand wider than 832px`).toBeGreaterThanOrEqual(1100);
      expect(rect.width, `${name} should cap at <= 1248px`).toBeLessThanOrEqual(1248.5);
      expect(rect.left, `${name} must not clip left`).toBeGreaterThanOrEqual(scrollerRect.left);
      expect(rect.right, `${name} must not clip right`).toBeLessThanOrEqual(scrollerRect.right + 0.5);
      // Symmetrically centered relative to the prose lane.
      const leftBreak = laneRect.left - rect.left;
      const rightBreak = rect.right - laneRect.right;
      expect(Math.abs(leftBreak - rightBreak), `${name} should break out symmetrically`).toBeLessThanOrEqual(2);
    }

    // User bubble tables stay inside the user bubble (never break out).
    expect(userTable.getBoundingClientRect().width).toBeLessThanOrEqual(userBubble.getBoundingClientRect().width + 0.5);

    // Zero horizontal overflow on both the timeline scroller and the page.
    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(document.documentElement.clientWidth + 1);
  });

  it("collapses cleanly within a narrow 640px viewport with 0 horizontal overflow", async () => {
    await page.viewport(640, 800);
    const host = await mount(<TimelineHarness />);

    await expect.poll(() => host.querySelector(".chat-markdown-table-container")).not.toBeNull();
    await expect.poll(() => host.querySelector('[data-live-visual][data-visual-mode="inline"]')).not.toBeNull();

    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const prose = lane.querySelector<HTMLElement>(".chat-markdown > p")!;
    const tableContainer = lane.querySelector<HTMLElement>(".chat-markdown-table-container")!;
    const inlineVisual = lane.querySelector<HTMLElement>('[data-live-visual][data-visual-mode="inline"]')!;
    const wideVisual = lane.querySelector<HTMLElement>('[data-live-visual][data-visual-mode="wide"]')!;

    const scrollerRect = scroller.getBoundingClientRect();
    for (const [name, el] of [
      ["prose", prose],
      ["table", tableContainer],
      ["live-html inline", inlineVisual],
      ["live-html wide", wideVisual],
    ] as const) {
      const rect = el.getBoundingClientRect();
      expect(rect.left, `${name} left at 640px`).toBeGreaterThanOrEqual(scrollerRect.left - 0.5);
      expect(rect.right, `${name} right at 640px`).toBeLessThanOrEqual(scrollerRect.right + 0.5);
      expect(rect.width, `${name} width at 640px`).toBeLessThanOrEqual(640);
    }

    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(document.documentElement.clientWidth + 1);
  });

  it("keeps rich blocks flush at max-width 100% inside [data-right-panel-surface-content] even when wide", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness inRightPanel />);

    await expect.poll(() => host.querySelector(".chat-markdown-table-container")).not.toBeNull();
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const tableContainer = lane.querySelector<HTMLElement>(".chat-markdown-table-container")!;
    const visual = lane.querySelector<HTMLElement>('[data-live-visual][data-visual-mode="wide"]')!;
    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;

    expect(tableContainer.getBoundingClientRect().width).toBeLessThanOrEqual(lane.getBoundingClientRect().width + 0.5);
    expect(visual.getBoundingClientRect().width).toBeLessThanOrEqual(lane.getBoundingClientRect().width + 0.5);
    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
  });

  it("updates reading width cleanly for data-chat-width='wide' and 'full', including bot calm timelines", async () => {
    await page.viewport(1440, 900);
    const host = await mount(<TimelineHarness botCalm />);

    await expect.poll(() => host.querySelector(".chat-markdown-table-container")).not.toBeNull();
    const scroller = host.querySelector<HTMLElement>('[data-testid="timeline-scroll"]')!;
    const lane = host.querySelector<HTMLElement>('[data-testid="assistant-lane"]')!;
    const tableContainer = lane.querySelector<HTMLElement>(".chat-markdown-table-container")!;
    const composer = host.querySelector<HTMLElement>('[data-testid="composer-shell"]')!;

    // Bot calm timeline starts at 52rem (832px), up from 43.75rem (700px).
    expect(Math.round(lane.getBoundingClientRect().width)).toBe(832);
    expect(Math.round(composer.getBoundingClientRect().width)).toBe(832);

    // Switch to "wide" -> 72rem (1152px) prose & composer, rich blocks expand smoothly past 1152px.
    document.documentElement.setAttribute("data-chat-width", "wide");
    await expect.poll(() => Math.round(lane.getBoundingClientRect().width)).toBe(1152);
    expect(Math.round(composer.getBoundingClientRect().width)).toBe(1152);
    expect(tableContainer.getBoundingClientRect().width).toBeGreaterThan(1152);
    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);

    // Switch to "full" -> 100% width with 0 breakout overflow.
    document.documentElement.setAttribute("data-chat-width", "full");
    await expect.poll(() => lane.getBoundingClientRect().width).toBeGreaterThan(1300);
    expect(Math.abs(tableContainer.getBoundingClientRect().width - (lane.getBoundingClientRect().width - 8))).toBeLessThanOrEqual(2);
    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(document.documentElement.clientWidth + 1);
  });
});
