// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native-reanimated", () => ({
  default: { View: (props: { children?: ReactNode }) => <div>{props.children}</div> },
  Easing: { bezier: () => "ease", inOut: (fn: unknown) => fn, ease: "ease" },
  ReduceMotion: { System: "system" },
  useReducedMotion: () => true,
  useSharedValue: (initial: number) => ({ value: initial }),
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  withRepeat: (v: unknown) => v,
  withSequence: (...steps: ReadonlyArray<unknown>) => steps[steps.length - 1],
  withTiming: (v: unknown) => v,
  cancelAnimation: () => {},
}));
vi.mock("react-native", () => ({
  View: (props: {
    children?: ReactNode;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
  }) => (
    <div
      data-testid={props.testID}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
    >
      {props.children}
    </div>
  ),
  Text: (props: {
    children?: ReactNode;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
  }) => (
    <span
      data-testid={props.testID}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
    >
      {props.children}
    </span>
  ),
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));

vi.mock("react-native-svg", () => ({
  default: (props: {
    children?: ReactNode;
    width?: number;
    height?: number;
    viewBox?: string;
    testID?: string;
  }) => (
    <svg
      data-testid={props.testID}
      width={props.width}
      height={props.height}
      viewBox={props.viewBox}
    >
      {props.children}
    </svg>
  ),
  Path: (props: {
    d?: string;
    stroke?: string;
    strokeWidth?: number;
    fill?: string;
    colorClassName?: string;
  }) => (
    <path
      d={props.d}
      stroke={props.stroke}
      strokeWidth={props.strokeWidth}
      fill={props.fill}
      data-color-class={props.colorClassName}
    />
  ),
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(component: T) => component,
}));

vi.mock("./GoatBotShimmerText", () => ({
  GoatBotShimmerText: (props: { label: string }) => <span>{props.label}</span>,
}));

import {
  classifyLibraryFileIcon,
  MobileBotMetaChip,
  MobileBotSvgIcon,
  MobileChannelPlatformLogo,
  MobileDiscordLogo,
  MobileTelegramLogo,
} from "./MobileBotSvgChips";
import { GoatBotEmptyChat } from "./GoatBotEmptyChat";
import { SafeGTContext } from "../../i18n/safeGT";
import { hashSource } from "generaltranslation/id";
import ko from "../../i18n/translations/ko.json";
import { GoatBotReplyExecutionCaption } from "./GoatBotModelDock";

let cleanup: (() => Promise<void>) | null = null;
async function unmountCurrent() {
  const dispose = cleanup;
  cleanup = null;
  if (dispose !== null) await dispose();
}
afterEach(unmountCurrent);

async function renderNode(node: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(node));
  cleanup = () => act(async () => root.unmount());
  return container;
}

it("classifies all 6 monochrome file-type icons cleanly", () => {
  expect(classifyLibraryFileIcon("shots/screen.png")).toBe("image");
  expect(classifyLibraryFileIcon("clips/demo.mp4")).toBe("video");
  expect(classifyLibraryFileIcon("src/app.tsx")).toBe("file-code");
  expect(classifyLibraryFileIcon("reports/q4.pdf")).toBe("file-text");
  expect(classifyLibraryFileIcon("bundles/release.tar.gz")).toBe("archive");
  expect(classifyLibraryFileIcon("misc/blob.bin")).toBe("file");
});

it("localizes starter labels and seeded drafts in Korean", async () => {
  const selected = vi.fn(() => true);
  const translate = (source: string, options?: Readonly<Record<string, unknown>>) => {
    const context = options?.$context as string | undefined;
    const key = hashSource({ source, ...(context ? { context } : {}), dataFormat: "ICU" });
    return (ko as Record<string, string>)[key] ?? source;
  };
  const container = await renderNode(
    <SafeGTContext value={translate}>
      <GoatBotEmptyChat title="GOAT" taskView={false} availability="ready" historyLoading={false} refusedBy={null} onSelectStarter={selected} />
    </SafeGTContext>,
  );
  const button = container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-starter-research"]')!;
  expect(button.textContent).toBe("조사 및 요약");
  await act(async () => button.click());
  expect(selected).toHaveBeenCalledWith("조사하고 요약해 주세요: ");
});

it("shows a static connecting line even when history is loading", async () => {
  const container = await renderNode(<GoatBotEmptyChat title="GOAT" taskView={false} availability="connecting" historyLoading refusedBy={null} />);
  expect(container.textContent).toContain("Connecting to machine…");
  expect(container.querySelector('[aria-label="Loading messages"]')).toBeNull();
  expect(container.textContent).not.toContain("Loading messages…");
  await unmountCurrent();
  const offline = await renderNode(<GoatBotEmptyChat title="GOAT" taskView={false} availability="offline" historyLoading refusedBy={null} />);
  expect(offline.textContent).toContain("computer is back online");
  expect(offline.textContent).not.toContain("Loading messages…");
});

it("renders standardized 24x24 strokeWidth 1.75 monochrome SVG icons and hairline chips", async () => {
  const container = await renderNode(
    <div>
      <MobileBotSvgIcon name="laptop" size={16} testID="icon-laptop" />
      <MobileBotMetaChip icon="cpu" label="GPT-6-Luna" testID="chip-model" />
    </div>,
  );
  const svg = container.querySelector('[data-testid="icon-laptop"]');
  expect(svg?.getAttribute("viewBox")).toBe("0 0 24 24");
  expect(svg?.getAttribute("width")).toBe("16");
  const path = svg?.querySelector("path");
  expect(path?.getAttribute("stroke")).toBe("currentColor");
  expect(path?.getAttribute("stroke-width")).toBe("1.75");
  const chip = container.querySelector('[data-testid="chip-model"]');
  expect(chip?.getAttribute("data-class")).toContain("border-border");
  expect(chip?.textContent).toBe("GPT-6-Luna");
});

it("renders role-aware SVG starter chips on ready empty chat and hides them during loading or offline (UX-STATE-01)", async () => {
  const onSelectStarter = vi.fn((_draft: string) => true);
  const mainContainer = await renderNode(
    <GoatBotEmptyChat
      title="GOAT Bot"
      taskView={false}
      availability="ready"
      historyLoading={false}
      refusedBy={null}
      face={<span data-testid="empty-hero-face" />}
      isMember={false}
      onSelectStarter={onSelectStarter}
    />,
  );
  expect(mainContainer.querySelector('[data-testid="empty-hero-face"]')).not.toBeNull();
  const mainButtons = [...mainContainer.querySelectorAll("button")];
  expect(mainButtons[0]?.textContent).toBe("Research & summarize");
  expect(mainButtons.length).toBeGreaterThanOrEqual(3);
  expect(mainButtons.length).toBeLessThanOrEqual(4);
  expect(mainButtons.every((btn) => btn.querySelector("svg") !== null)).toBe(true);
  await act(async () => mainButtons[0]?.click());
  expect(onSelectStarter).toHaveBeenCalledTimes(1);
  expect(onSelectStarter.mock.calls[0]?.[0]).toBe("Research and summarize ");

  // Member bot gets role-aware starter prompts distinct from main bot.
  await unmountCurrent();
  const memberContainer = await renderNode(
    <GoatBotEmptyChat
      title="Ops Bot"
      taskView={false}
      availability="ready"
      historyLoading={false}
      refusedBy={null}
      face={<span data-testid="empty-hero-face" />}
      isMember
      onSelectStarter={onSelectStarter}
    />,
  );
  const memberLabels = [...memberContainer.querySelectorAll("button")].map((btn) =>
    btn.getAttribute("aria-label"),
  );
  const mainLabels = mainButtons.map((btn) => btn.getAttribute("aria-label"));
  expect(memberLabels.length).toBeGreaterThanOrEqual(3);
  expect(memberLabels).not.toEqual(mainLabels);

  // Loading and offline states must never show starter chips.
  for (const state of [
    { availability: "ready", historyLoading: true },
    { availability: "connecting", historyLoading: false },
    { availability: "offline", historyLoading: false },
    { availability: "error", historyLoading: false },
  ]) {
    await unmountCurrent();
    const blocked = await renderNode(
      <GoatBotEmptyChat
        title="GOAT Bot"
        taskView={false}
        availability={state.availability}
        historyLoading={state.historyLoading}
        refusedBy={null}
        face={<span data-testid="empty-hero-face" />}
        onSelectStarter={onSelectStarter}
      />,
    );
    expect(blocked.querySelectorAll("button")).toHaveLength(0);
  }
});

it("renders GoatBotReplyExecutionCaption as quiet monochrome micro-chips instead of a middot chain", async () => {
  const container = await renderNode(
    <GoatBotReplyExecutionCaption text="Codex · n1 · Backup model" locale="en" />,
  );
  const caption = container.querySelector('[data-testid="goat-bot-reply-execution"]');
  expect(caption?.getAttribute("aria-label")).toBe("Ran on: Codex · n1 · Backup model");
  const chips = [...(caption?.querySelectorAll('[data-testid^="execution-chip-"]') ?? [])];
  expect(chips.map((node) => node.textContent)).toEqual(["Codex", "n1", "Backup model"]);
  expect(caption?.textContent).not.toContain("·");
});

it("renders Discord and Telegram SVG brand logos cleanly", async () => {
  const container = await renderNode(
    <div>
      <MobileDiscordLogo size={18} testID="logo-discord" />
      <MobileTelegramLogo size={18} testID="logo-telegram" />
      <MobileChannelPlatformLogo platform="discord" size={20} testID="logo-via-switch" />
    </div>,
  );
  const discord = container.querySelector('[data-testid="logo-discord"]');
  const telegram = container.querySelector('[data-testid="logo-telegram"]');
  const switched = container.querySelector('[data-testid="logo-via-switch"]');
  expect(discord?.getAttribute("viewBox")).toBe("0 0 24 24");
  expect(discord?.querySelector("path")?.getAttribute("fill")).toBe("#5865F2");
  expect(telegram?.getAttribute("viewBox")).toBe("0 0 24 24");
  expect(telegram?.querySelectorAll("path")).toHaveLength(2);
  expect(switched?.getAttribute("width")).toBe("20");
});
