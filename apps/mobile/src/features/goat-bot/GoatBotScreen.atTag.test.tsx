import "./goatBotScreenTestHarness";
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

import { BotId, ChannelTaskId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import { act } from "react";
import { Platform } from "react-native";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import {
  backHandlers,
  bot,
  list,
  navigation,
  render,
  screenSession,
  setupComposer,
  typeInto,
  workspaceDetail,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
import { GoatBotSuggestTray } from "./GoatBotSuggestTray";
import { MobileBotHomeChip } from "./MobileBotHomeChip";
import { goatBotChatItemType } from "./goatBotAtTag";

const ENV_ID = EnvironmentId.make("env-1");

const mainBot: BotProfile = {
  botId: BotId.make("main"),
  role: "main",
  name: "GOAT Bot",
  avatar: null,
  purpose: "Coordinator",
  defaultModelSelection: null,
  defaultProjectId: null,
  environmentId: ENV_ID,
  sessionThreadId: ThreadId.make("thr-main"),
  state: "active",
  createdAt: "2026-12-09T00:00:00Z",
  updatedAt: "2026-12-09T00:00:00Z",
};

const scoutBot: BotProfile = {
  botId: BotId.make("scout"),
  role: "member",
  name: "Scout",
  avatar: null,
  purpose: "CI reviews",
  defaultModelSelection: null,
  defaultProjectId: null,
  environmentId: ENV_ID,
  sessionThreadId: ThreadId.make("thr-scout"),
  state: "active",
  createdAt: "2026-12-09T00:00:00Z",
  updatedAt: "2026-12-09T00:00:00Z",
};

const koreanBot: BotProfile = {
  botId: BotId.make("ko-research"),
  role: "member",
  name: "리서치 봇",
  avatar: null,
  purpose: "문서 요약",
  defaultModelSelection: null,
  defaultProjectId: null,
  environmentId: ENV_ID,
  sessionThreadId: ThreadId.make("thr-ko"),
  state: "active",
  createdAt: "2026-12-09T00:00:00Z",
  updatedAt: "2026-12-09T00:00:00Z",
};

beforeEach(() => {
  setupComposer();
  screenSession.rows = [bot];
  screenSession.send.mockClear();
  workspaceDetail.select.mockClear();
  navigation.canGoBack.mockReset();
  navigation.canGoBack.mockReturnValue(false);
  navigation.goBack.mockClear();
  backHandlers.clear();
  Platform.OS = "ios";
});

afterEach(() => {
  Platform.OS = "ios";
});

it("hides the top @ bot tag bar for single-bot chats and task screens", async () => {
  const single = await render(<GoatBotScreen visible main={mainBot} rosterBots={[mainBot]} />);
  expect(single.container.querySelector('[data-testid="goat-bot-tag-bar"]')).toBeNull();
  await single.unmount();

  screenSession.supportsTaskThreads = true;
  const taskView = await render(
    <GoatBotScreen
      visible
      main={mainBot}
      rosterBots={[mainBot, scoutBot]}
      taskId={ChannelTaskId.make("task-1")}
    />,
  );
  expect(taskView.container.querySelector('[data-testid="goat-bot-tag-bar"]')).toBeNull();
  await taskView.unmount();
  screenSession.supportsTaskThreads = false;
});

it("tags @bot from the top bar, prepends deduplicated @handle on send, clears without losing draft, and switches chats", async () => {
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, scoutBot, koreanBot]} />,
  );
  try {
    expect(view.container.querySelector('[data-testid="goat-bot-tag-bar"]')).not.toBeNull();

    // 1-tap tag @Scout at the top.
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-chip-scout"]')?.click();
    });
    expect(view.container.querySelector('[data-testid="goat-bot-tagged-pill-scout"]')).not.toBeNull();

    await typeInto(view.container, "check fast CI");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("@Scout check fast CI", []);

    // Already-present @Scout is not duplicated.
    await typeInto(view.container, "ask @Scout again");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("ask @Scout again", []);

    // Tagging a Korean bot prepends @리서치-봇 cleanly.
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-chip-ko-research"]')?.click();
    });
    await typeInto(view.container, "보고서 정리해줘");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("@리서치-봇 보고서 정리해줘", []);

    // Clearing the tag keeps the user's draft text intact.
    await typeInto(view.container, "keep my draft");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-clear"]')?.click();
    });
    expect(view.container.querySelector('[data-testid="goat-bot-tagged-active"]')).toBeNull();
    const input = view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
    expect(input?.value).toBe("keep my draft");

    // Tag Scout again and tap Open to jump directly into Scout's chat.
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-chip-scout"]')?.click();
    });
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-open-scout"]')?.click();
    });
    expect(workspaceDetail.select).toHaveBeenCalledWith({
      name: "GoatBot",
      params: { botId: "scout" },
    });

    // Switching member bot resets any active top tag cleanly without stale tags or cross-component render updates.
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[data-testid="goat-bot-tag-chip-scout"]')?.click();
    });
    expect(view.container.querySelector('[data-testid="goat-bot-tagged-pill-scout"]')).not.toBeNull();
    await view.rerender(
      <GoatBotScreen visible main={mainBot} member={scoutBot} rosterBots={[mainBot, scoutBot, koreanBot]} />,
    );
    expect(view.container.querySelector('[data-testid="goat-bot-tagged-active"]')).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("isolates composer keystrokes from GoatBotScreen feed re-renders and tunes LegendList virtualization", async () => {
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, scoutBot]} />,
  );
  try {
    expect(list.props?.estimatedItemSize).toBe(140);
    expect(list.props?.drawDistance).toBe(500);
    expect(list.props?.getItemType).toBe(goatBotChatItemType);
    expect(list.props?.scrollEventThrottle).toBe(16);

    const initialRenderItem = list.props?.renderItem;
    const initialExtraData = list.props?.extraData;

    await typeInto(view.container, "H");
    await typeInto(view.container, "Hello");
    await typeInto(view.container, "Hello world");

    // Typing inside GoatBotComposerPane must not re-render GoatBotScreen or invalidate LegendList props.
    expect(list.props?.renderItem).toBe(initialRenderItem);
    expect(list.props?.extraData).toBe(initialExtraData);
  } finally {
    await view.unmount();
  }
});

it("dismisses GoatBotSuggestTray on Android hardware Back before popping the screen", async () => {
  Platform.OS = "android";
  const onDismiss = vi.fn();
  const onSelect = vi.fn();
  const view = await render(
    <GoatBotSuggestTray
      items={[
        {
          id: "bot:scout",
          kind: "bot",
          botId: "scout",
          label: "@Scout",
          description: "CI reviews",
          insert: "@Scout",
        },
      ]}
      onSelect={onSelect}
      onDismiss={onDismiss}
    />,
  );
  try {
    expect(backHandlers.size).toBe(1);
    const [handler] = [...backHandlers];
    expect(handler?.()).toBe(true);
    expect(onDismiss).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
  expect(backHandlers.size).toBe(0);
});

it("renders an Android 48dp Back button beside MobileBotHomeChip when onBack is provided", async () => {
  Platform.OS = "android";
  const onBack = vi.fn();
  const onOpen = vi.fn();
  const view = await render(
    <MobileBotHomeChip botName="GOAT Bot" onOpen={onOpen} onBack={onBack} />,
  );
  try {
    const backButton = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="goat-bot-android-back"]',
    );
    expect(backButton).not.toBeNull();
    expect(backButton?.getAttribute("data-class")).toContain("min-h-[48px]");
    expect(backButton?.getAttribute("data-class")).toContain("min-w-[48px]");
    await act(async () => backButton?.click());
    expect(onBack).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});
