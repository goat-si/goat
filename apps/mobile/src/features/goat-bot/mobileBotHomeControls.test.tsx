// @vitest-environment jsdom
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const platform = vi.hoisted(() => ({ OS: "ios" as "ios" | "android" }));
vi.mock("react-native", () => ({
  Platform: platform,
  StyleSheet: { hairlineWidth: 1 },
  View: (props: {
    children?: ReactNode;
    className?: string;
    accessibilityRole?: string;
    pointerEvents?: string;
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
  }) => (
    <div
      role={props.accessibilityRole}
      data-class={props.className}
      data-pointer-events={props.pointerEvents}
      aria-hidden={props.accessibilityElementsHidden}
      data-important={props.importantForAccessibility}
    >
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean };
    onPress?: () => void;
  }) => (
    <button
      role={props.accessibilityRole}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      aria-selected={props.accessibilityState?.selected}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-svg", () => ({
  default: (props: { children?: ReactNode }) => <svg>{props.children}</svg>,
  Path: () => null,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

import { SafeGTContext } from "../../i18n/safeGT";
import { koreanGt } from "./koreanGt.test-support";
import { MobileBotSectionAction, MobileBotSegmented, MobileBotSheetHeader } from "./mobileBotHomeControls";

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  await act(async () => root?.unmount());
  root = undefined;
  platform.OS = "ios";
});
async function render(node: ReactNode) {
  root ??= createRoot(container);
  await act(async () => root?.render(node));
}
const TABS = [
  { value: "Home", label: "홈" },
  { value: "Library", label: "라이브러리" },
] as const;
// Every control's own box is a full touch target; the pill or glyph inside it is the smaller drawing.
const fullTarget = (element: Element | null | undefined) =>
  /(^| )min-h-\[44px\]( |$)/.test(element?.getAttribute("data-class") ?? "") &&
  /(^| )android:min-h-\[48px\]( |$)/.test(element?.getAttribute("data-class") ?? "");

it("puts Close, the Home / Library control and Edit on one header row", async () => {
  const onSelect = vi.fn();
  const onClose = vi.fn();
  const onEdit = vi.fn();
  await render(
    <SafeGTContext value={koreanGt}>
      <MobileBotSheetHeader tabs={TABS} active="Home" onSelect={onSelect} onClose={onClose} onEdit={onEdit} covered={false} />
    </SafeGTContext>,
  );
  const buttons = [...container.querySelectorAll("button")];
  // One row, in reading order: Close, the two segments, Edit.
  expect(buttons.map((button) => button.textContent || button.getAttribute("aria-label"))).toEqual([
    "닫기",
    "홈",
    "라이브러리",
    "봇 편집",
  ]);
  expect(buttons.every(fullTarget)).toBe(true);
  const tabs = [...container.querySelectorAll('[role="tablist"] [role="tab"]')];
  expect(tabs.map((tab) => tab.getAttribute("aria-selected"))).toEqual(["true", "false"]);
  await act(async () => (tabs[1] as HTMLButtonElement).click());
  expect(onSelect).toHaveBeenCalledWith("Library");
  await act(async () => buttons[0]?.click());
  await act(async () => buttons[3]?.click());
  expect(onClose).toHaveBeenCalledOnce();
  expect(onEdit).toHaveBeenCalledOnce();
});

it("keeps the control centred with no Edit, and draws no grab bar on Android", async () => {
  await render(<MobileBotSheetHeader tabs={TABS} active="Library" onSelect={vi.fn()} onClose={vi.fn()} covered={false} />);
  expect([...container.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["Close", "홈", "라이브러리"]);
  // The trailing side keeps a target-wide spacer, so the control does not slide toward the edge.
  expect(container.querySelector('[data-class="min-w-[44px] android:min-w-[48px]"]')).not.toBeNull();
  expect(container.querySelector('[data-class~="w-9"]')).not.toBeNull();
  platform.OS = "android";
  await render(<MobileBotSheetHeader tabs={TABS} active="Home" onSelect={vi.fn()} onClose={vi.fn()} covered={false} />);
  expect(container.querySelector('[data-class~="w-9"]')).toBeNull();
});

it("takes no touch and no assistive focus while a peek or board covers the sheet", async () => {
  await render(<MobileBotSheetHeader tabs={TABS} active="Home" onSelect={vi.fn()} onClose={vi.fn()} covered />);
  const header = container.firstElementChild;
  expect(header?.getAttribute("data-pointer-events")).toBe("none");
  expect(header?.getAttribute("aria-hidden")).toBe("true");
  expect(header?.getAttribute("data-important")).toBe("no-hide-descendants");
  await render(<MobileBotSheetHeader tabs={TABS} active="Home" onSelect={vi.fn()} onClose={vi.fn()} covered={false} />);
  expect(container.firstElementChild?.getAttribute("data-pointer-events")).toBe("auto");
  expect(container.firstElementChild?.getAttribute("data-important")).toBe("auto");
});

it("a segment and a section action are full targets around their smaller drawing", async () => {
  const onPress = vi.fn();
  await render(
    <>
      <MobileBotSegmented options={[{ value: "all", label: "All", icon: "layers" }, { value: "media", label: "Media" }]} selected="media" onSelect={vi.fn()} />
      <MobileBotSectionAction icon="repeat" label="New routine" onPress={onPress} />
    </>,
  );
  const buttons = [...container.querySelectorAll("button")];
  expect(buttons.map((button) => button.textContent)).toEqual(["All", "Media", "New routine"]);
  expect(buttons.every(fullTarget)).toBe(true);
  // The raised pill is the selected segment's drawing only.
  const pills = buttons.slice(0, 2).map((button) => button.firstElementChild?.getAttribute("data-class") ?? "");
  expect(pills.map((pill) => pill.includes("bg-grouped-card"))).toEqual([false, true]);
  expect(pills.every((pill) => pill.includes("h-[30px]"))).toBe(true);
  await act(async () => buttons[2]?.click());
  expect(onPress).toHaveBeenCalledOnce();
});
