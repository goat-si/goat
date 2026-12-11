// @vitest-environment jsdom
// A bot reply holding a live visual (goat-viz: fenced live-html / chart-json) takes the chat's width and never folds,
// so the chart or page is not squeezed into a narrow bubble or clipped by "Show more".
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; className?: string; style?: unknown; testID?: string }) => (
    <div data-testid={props.testID} data-class={props.className} data-style={JSON.stringify(props.style ?? null)}>
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  Pressable: (props: { children?: ReactNode; accessibilityLabel?: string; onPress?: () => void }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 14, lineHeight: 20 }),
}));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("./GoatBotFace", () => ({ GoatBotProgressFace: () => null }));
vi.mock("./GoatBotShimmerText", () => ({ GoatBotShimmerText: () => null }));
// Tables are GoatBotTimelineRow.test's; these replies hold none.
vi.mock("./GoatBotTableCard", () => ({ GoatBotTableCard: (props: { children?: ReactNode }) => props.children }));
// The message long press and Copy are GoatBotMessageActions.test's; its native menus are not loaded here.
vi.mock("./GoatBotMessageActions", () => ({
  GoatBotMessageActions: (props: { children?: ReactNode }) => props.children,
  GoatBotMessageCopyButton: () => null,
}));

import { hasGoatBotMarkdown } from "@goat2/client-runtime/goatBot";

import { shouldCollapseGoatBotBubble } from "./GoatBotCollapsibleBubble";
import { hasGoatBotLiveVisual } from "./goatBotLiveVisuals";
import { GoatBotReplyCards } from "./GoatBotReplyCards";

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
});

async function draw(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  unmount = () => act(async () => root.unmount());
  return container;
}

const notes = Array.from({ length: 14 }, (_, index) => `Line ${index + 1} of notes.`).join("\n");
const liveHtml = ["Here is the trend:", "", "```live-html", "<div class=\"viz-card\">chart</div>", "```", "", notes].join("\n");
const chartJson = ["```chart-json", '{"type":"bar","data":[1,2,3]}', "```", "", notes].join("\n");
const plainCode = liveHtml.replace("```live-html", "```html");

it("finds live-html and chart-json visuals, never one inside another fence, and reads them as Markdown", () => {
  expect(hasGoatBotLiveVisual(liveHtml)).toBe(true);
  expect(hasGoatBotLiveVisual(chartJson)).toBe(true);
  expect(hasGoatBotLiveVisual(plainCode)).toBe(false);
  expect(hasGoatBotLiveVisual(["````md", "```live-html", "<b>x</b>", "```", "````"].join("\n"))).toBe(false);
  // The bubble hands the reply to the Markdown renderer, which draws the visual.
  expect(hasGoatBotMarkdown(liveHtml)).toBe(true);
  expect(hasGoatBotMarkdown(chartJson)).toBe(true);
});

it("never folds a long reply holding a visual; the same length without one still folds", () => {
  expect(shouldCollapseGoatBotBubble({ text: liveHtml })).toBe(false);
  expect(shouldCollapseGoatBotBubble({ text: chartJson })).toBe(false);
  expect(shouldCollapseGoatBotBubble({ text: plainCode })).toBe(true);
});

it("draws a reply holding a visual in a full-width bubble without a fold, and others at the usual width", async () => {
  const renderText = (text: string) => <span>{text}</span>;
  const wide = await draw(<GoatBotReplyCards text={liveHtml} renderText={renderText} collapsible />);
  const card = wide.querySelector<HTMLElement>('[data-testid="goat-bot-card-wide"]');
  expect(card).not.toBeNull();
  expect(card?.dataset.class).toContain("self-stretch");
  expect(card?.dataset.style).toContain('"maxWidth":"100%"');
  expect(wide.querySelector('[data-testid="goat-bot-collapsible-clip"]')).toBeNull();
  expect(wide.textContent).not.toContain("Show more");
  await unmount?.();

  const narrow = await draw(<GoatBotReplyCards text={plainCode} renderText={renderText} collapsible />);
  expect(narrow.querySelector('[data-testid="goat-bot-card-wide"]')).toBeNull();
  const bubble = narrow.querySelector<HTMLElement>('[data-class~="self-start"][data-class~="bg-goat-bot-message"]');
  expect(bubble?.dataset.class).toContain("border-goat-bot-message-border");
  expect(bubble?.dataset.style).toContain('"maxWidth":"88%"');
  expect(narrow.textContent).toContain("Show more");
});
