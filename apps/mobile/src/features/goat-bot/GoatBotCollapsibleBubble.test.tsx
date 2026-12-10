// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
    testID?: string;
    pointerEvents?: string;
  }) => (
    <div
      data-testid={props.testID}
      data-class={props.className}
      data-style={JSON.stringify(props.style ?? null)}
      data-pointer-events={props.pointerEvents}
    >
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode; className?: string; style?: unknown }) => (
    <span data-class={props.className} data-style={JSON.stringify(props.style ?? null)}>
      {props.children}
    </span>
  ),
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean };
    onPress?: () => void;
  }) => (
    <button
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      onClick={props.onPress}
    >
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
// The message long press and Copy are GoatBotMessageActions.test's; its native menus are not loaded here.
vi.mock("./GoatBotMessageActions", () => ({
  GoatBotMessageActions: (props: { children?: ReactNode }) => props.children,
  GoatBotMessageCopyButton: () => null,
}));

import {
  GoatBotCollapsibleBubble,
  shouldCollapseGoatBotBubble,
} from "./GoatBotCollapsibleBubble";
import { goatBotGroupedCornerStyle, goatBotRowGap } from "./GoatBotMessageParts";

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
  return {
    container,
    rerender: (next: ReactNode) => act(async () => root.render(next)),
  };
}

const LONG_TEXT = "Detailed report line. ".repeat(30); // > 500 chars
const THIRTEEN_LINES = Array.from({ length: 13 }, (_, i) => `Line ${i + 1}`).join("\n");

it("folds long non-streaming replies with Show more and expands in-place to Show less", async () => {
  expect(shouldCollapseGoatBotBubble({ text: "Short reply" })).toBe(false);
  expect(shouldCollapseGoatBotBubble({ text: LONG_TEXT })).toBe(true);
  expect(shouldCollapseGoatBotBubble({ text: THIRTEEN_LINES })).toBe(true);
  expect(shouldCollapseGoatBotBubble({ text: LONG_TEXT, streaming: true })).toBe(false);
  // A long reply with headings folds like any other: no document card stands in for it.
  expect(
    shouldCollapseGoatBotBubble({ text: "## Done\n\n" + LONG_TEXT + "\n\n## Next\n\n" + LONG_TEXT }),
  ).toBe(true);

  const view = await draw(
    <GoatBotCollapsibleBubble text={LONG_TEXT}>
      <span>{LONG_TEXT}</span>
    </GoatBotCollapsibleBubble>,
  );
  const clip = () => view.container.querySelector('[data-testid="goat-bot-collapsible-clip"]');
  const fade = () => view.container.querySelector('[data-testid="goat-bot-collapsible-fade"]');
  const toggle = () => view.container.querySelector<HTMLButtonElement>("button");

  expect(clip()).not.toBeNull();
  expect(JSON.parse(clip()?.getAttribute("data-style") ?? "null")).toMatchObject({
    overflow: "hidden",
  });
  expect(fade()).not.toBeNull();
  expect(toggle()?.textContent).toBe("Show more");
  expect(toggle()?.getAttribute("aria-expanded")).toBe("false");
  expect(toggle()?.getAttribute("data-class")).toContain("min-h-[44px]");

  // Expand in-place.
  await act(async () => toggle()?.click());
  expect(fade()).toBeNull();
  expect(toggle()?.textContent).toBe("Show less");
  expect(toggle()?.getAttribute("aria-expanded")).toBe("true");

  // Collapse back in-place.
  await act(async () => toggle()?.click());
  expect(fade()).not.toBeNull();
  expect(toggle()?.textContent).toBe("Show more");
});

it("leaves streaming bubbles unfolded", async () => {
  const streamingView = await draw(
    <GoatBotCollapsibleBubble text={LONG_TEXT} streaming>
      <span>{LONG_TEXT}</span>
    </GoatBotCollapsibleBubble>,
  );
  expect(streamingView.container.querySelector("button")).toBeNull();
  expect(streamingView.container.querySelector('[data-testid="goat-bot-collapsible-fade"]')).toBeNull();
});

it("tightens grouped bot row gap to 4px and softens touching inner-left corners to 6px", () => {
  expect(goatBotRowGap("single")).toBe(16);
  expect(goatBotRowGap("first")).toBe(16);
  expect(goatBotRowGap("middle")).toBe(4);
  expect(goatBotRowGap("last")).toBe(4);

  expect(goatBotGroupedCornerStyle("single")).toBeUndefined();
  expect(goatBotGroupedCornerStyle("first")).toEqual({ borderBottomLeftRadius: 6 });
  expect(goatBotGroupedCornerStyle("middle")).toEqual({
    borderTopLeftRadius: 6,
    borderBottomLeftRadius: 6,
  });
  expect(goatBotGroupedCornerStyle("last")).toEqual({ borderTopLeftRadius: 6 });
});

it("preserves the child when streaming finishes", async () => {
  const view = await draw(<GoatBotCollapsibleBubble text={LONG_TEXT} streaming><input defaultValue="original" /></GoatBotCollapsibleBubble>);
  const child = view.container.querySelector("input")!;
  child.value = "edited";
  await view.rerender(<GoatBotCollapsibleBubble text={LONG_TEXT} streaming={false}><input defaultValue="original" /></GoatBotCollapsibleBubble>);
  expect(view.container.querySelector("input")).toBe(child);
  expect(view.container.querySelector("input")?.value).toBe("edited");
});
