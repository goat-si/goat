import "./goatBotScreenTestHarness";
vi.mock("../../state/entities", () => ({
  useThreadShell: () => null,
  useEnvironmentServerConfig: () => null,
  useQuietThreadShells: () => [],
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: [], presentationById: new Map() }),
}));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

import { BotId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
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
  triggers,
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
  name: "GOAT",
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

const newBot: BotProfile = {
  botId: BotId.make("new-bot"),
  role: "member",
  name: "New-bot",
  avatar: "cloud",
  color: "ember",
  purpose: "CI reviews",
  defaultModelSelection: null,
  defaultProjectId: null,
  environmentId: ENV_ID,
  sessionThreadId: ThreadId.make("thr-new-bot"),
  state: "active",
  createdAt: "2026-12-09T00:00:00Z",
  updatedAt: "2026-12-09T00:00:00Z",
};

const shuffleBot: BotProfile = {
  botId: BotId.make("shuffle"),
  role: "member",
  name: "셔플",
  avatar: "squircle",
  color: "wheat",
  purpose: "문서 요약",
  defaultModelSelection: null,
  defaultProjectId: null,
  environmentId: ENV_ID,
  sessionThreadId: ThreadId.make("thr-shuffle"),
  state: "active",
  createdAt: "2026-12-09T00:00:00Z",
  updatedAt: "2026-12-09T00:00:00Z",
};

beforeEach(() => {
  setupComposer();
  screenSession.rows = [bot];
  screenSession.environmentId = ENV_ID;
  screenSession.threadId = ThreadId.make("thr-main");
  screenSession.send.mockClear();
  triggers.sources = null;
  navigation.canGoBack.mockReset();
  navigation.canGoBack.mockReturnValue(false);
  navigation.goBack.mockClear();
  backHandlers.clear();
  Platform.OS = "ios";
});

afterEach(() => {
  triggers.sources = null;
  Platform.OS = "ios";
});

it("keeps the top area one line with no bot shortcut chip bar and no extra chat switcher row for a single chat", async () => {
  const closedTabBot: BotProfile = {
    ...mainBot,
    chatTabs: [{ threadId: ThreadId.make("thr-closed"), closedAt: "2026-12-12T00:00:00Z" }],
  };
  const view = await render(
    <GoatBotScreen visible main={closedTabBot} rosterBots={[closedTabBot, newBot, shuffleBot]} />,
  );
  try {
    // Top bot chip bar is gone even with 3 active bots.
    expect(view.container.querySelector('[data-testid="goat-bot-tag-bar"]')).toBeNull();
    // Single open chat renders no extra switcher row below the header.
    expect(view.container.querySelector('[data-testid="goat-bot-chats"]')).toBeNull();
    // `+` (New chat) and `↺` (Reopen closed chat) live in the single top header line.
    expect(view.container.querySelector('[data-testid="goat-bot-chat-new"]')).not.toBeNull();
    expect(view.container.querySelector('[data-testid="goat-bot-header-reopen"]')).not.toBeNull();
  } finally {
    await view.unmount();
  }
});

it("addresses the message to a bot picked from @: the box says To 셔플, the text keeps no @, and 셔플's chat opens", async () => {
  triggers.sources = { skills: [], threads: [], machines: [], providerCommands: [] };
  workspaceDetail.select.mockClear();
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, newBot, shuffleBot]} />,
  );
  try {
    const input = view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')!;
    await act(async () => {
      input.focus();
    });
    await typeInto(view.container, "@셔");
    const tray = view.container.querySelector('[data-testid="goat-bot-suggest-tray"]');
    expect(tray?.querySelector("[data-avatar]")).not.toBeNull();
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Tag bot @셔플"]')?.click();
    });

    // The pick leaves no @handle in the text; the box names the recipient instead.
    expect(input.value).toBe("");
    expect(view.container.querySelector('[aria-label="Sending to 셔플"]')?.textContent).toBe("To 셔플");
    await typeInto(view.container, "보고서 정리해줘");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("보고서 정리해줘", [], {
      botId: "shuffle",
      threadId: "thr-shuffle",
    });
    expect(workspaceDetail.select).toHaveBeenLastCalledWith({ name: "GoatBot", params: { botId: "shuffle" } });
    // Sent: the recipient goes back to the chat's own bot.
    expect(view.container.querySelector('[aria-label="Sending to 셔플"]')).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("removing the recipient sends to the chat's own bot", async () => {
  triggers.sources = { skills: [], threads: [], machines: [], providerCommands: [] };
  workspaceDetail.select.mockClear();
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, newBot, shuffleBot]} />,
  );
  try {
    await act(async () => {
      view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')?.focus();
    });
    await typeInto(view.container, "@New");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Tag bot @New-bot"]')?.click();
    });
    expect(view.container.querySelector('[aria-label="Sending to New-bot"]')).not.toBeNull();
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Stop sending to New-bot"]')?.click();
    });
    expect(view.container.querySelector('[aria-label="Sending to New-bot"]')).toBeNull();
    await typeInto(view.container, "hi");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("hi", []);
    expect(workspaceDetail.select).not.toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it("a hand-typed @handle reaches that bot, and one no active bot answers to is refused in the box", async () => {
  triggers.sources = { skills: [], threads: [], machines: [], providerCommands: [] };
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, newBot, shuffleBot]} />,
  );
  try {
    await typeInto(view.container, "@셔플 요약해줘");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    expect(screenSession.send).toHaveBeenLastCalledWith("요약해줘", [], {
      botId: "shuffle",
      threadId: "thr-shuffle",
    });

    screenSession.send.mockClear();
    await typeInto(view.container, "@ghost hi");
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click();
    });
    // Never delivered to the current bot: nothing is sent and the box says why.
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(view.container.textContent).toContain("No active bot is named @ghost. Pick one from the @ list.");
  } finally {
    await view.unmount();
  }
});

it("isolates composer keystrokes from GoatBotScreen feed re-renders and tunes LegendList virtualization", async () => {
  const view = await render(
    <GoatBotScreen visible main={mainBot} rosterBots={[mainBot, newBot]} />,
  );
  try {
    expect(list.props?.estimatedItemSize).toBe(140);
    expect(list.props?.drawDistance).toBe(500);
    expect(list.props?.getItemType).toBe(goatBotChatItemType);
    expect(list.props?.scrollEventThrottle).toBe(32);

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
          id: "bot:new-bot",
          kind: "bot",
          botId: "new-bot",
          bot: { botId: "new-bot", name: "New-bot", role: "member", avatar: "cloud", color: "ember" },
          label: "@New-bot",
          description: "CI reviews",
          insert: "@New-bot",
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

it("renders Android 48dp Back and New chat (+) buttons on one line in MobileBotHomeChip", async () => {
  Platform.OS = "android";
  const onBack = vi.fn();
  const onOpen = vi.fn();
  const onNewChat = vi.fn();
  const view = await render(
    <MobileBotHomeChip botName="GOAT" onOpen={onOpen} onBack={onBack} onNewChat={onNewChat} />,
  );
  try {
    const backButton = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="goat-bot-android-back"]',
    );
    const newChatButton = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="goat-bot-chat-new"]',
    );
    expect(backButton).not.toBeNull();
    expect(backButton?.getAttribute("data-class")).toContain("min-h-[48px]");
    expect(backButton?.getAttribute("data-class")).toContain("min-w-[48px]");
    expect(newChatButton).not.toBeNull();
    expect(newChatButton?.getAttribute("data-class")).toContain("min-h-[48px]");
    expect(newChatButton?.getAttribute("data-class")).toContain("min-w-[48px]");
    await act(async () => backButton?.click());
    await act(async () => newChatButton?.click());
    expect(onBack).toHaveBeenCalledTimes(1);
    expect(onNewChat).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});
