// @vitest-environment jsdom
import "./goatBotScreenTestHarness";
import { ChannelTaskId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import { act } from "react";
import { Platform } from "react-native";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => false,
}));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: null }),
}));

import {
  keyboard,
  navigation,
  render,
  screenSession,
  setupComposer,
  setupTaskNavigation,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

const shuffle = {
  botId: "shuffle",
  name: "셔플",
  role: "member",
  environmentId: "env",
  sessionThreadId: "shuffle-thread",
  state: "active",
  avatar: null,
  defaultModelSelection: null,
} as unknown as BotProfile;

beforeEach(() => {
  Platform.OS = "ios";
  setupTaskNavigation();
  setupComposer();
  screenSession.environmentId = "env";
  screenSession.threadId = "shuffle-thread";
  screenSession.supportsTaskThreads = true;
  navigation.canGoBack.mockReset();
  navigation.canGoBack.mockReturnValue(true);
  navigation.goBack.mockReset();
  keyboard.dismiss.mockReset();
});

afterEach(() => {
  Platform.OS = "ios";
  screenSession.liveStatus = null;
  screenSession.activeWork = [];
  screenSession.workBack = null;
  screenSession.environmentId = null;
  screenSession.threadId = null;
  screenSession.supportsTaskThreads = false;
});

it("pushes active worker thread over the originating Bot Chat and dismisses the keyboard", async () => {
  screenSession.liveStatus = { kind: "background", count: 1 };
  screenSession.activeWork = [
    {
      taskId: ChannelTaskId.make("task-1"),
      title: "Analyze repo",
      worker: {
        environmentId: EnvironmentId.make("env"),
        threadId: ThreadId.make("worker-1"),
      },
    },
  ];
  const view = await render(<GoatBotScreen visible member={shuffle} />);
  try {
    const pill = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label*="Analyze repo"]',
    );
    expect(pill).not.toBeNull();
    await act(async () => pill?.click());

    expect(keyboard.dismiss).toHaveBeenCalled();
    expect(navigation.dispatch).toHaveBeenCalledWith({
      type: "PUSH",
      payload: {
        name: "Thread",
        params: { environmentId: "env", threadId: "worker-1" },
      },
    });
  } finally {
    await view.unmount();
  }
});

it("pushes active task screen preserving the originating botId when no worker thread is bound", async () => {
  screenSession.liveStatus = { kind: "background", count: 1 };
  screenSession.activeWork = [
    {
      taskId: ChannelTaskId.make("task-2"),
      title: "Daily summary",
      worker: null,
    },
  ];
  const view = await render(<GoatBotScreen visible member={shuffle} />);
  try {
    const pill = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label*="Daily summary"]',
    );
    expect(pill).not.toBeNull();
    await act(async () => pill?.click());

    expect(keyboard.dismiss).toHaveBeenCalled();
    expect(navigation.dispatch).toHaveBeenCalledWith({
      name: "GoatBot",
      params: { taskId: "task-2", botId: "shuffle", taskTitle: "Daily summary" },
    });
  } finally {
    await view.unmount();
  }
});

it("passes onBack to MobileBotWork on iOS task screens and pops back to the Bot Chat", async () => {
  const mainChat = await render(<GoatBotScreen visible member={shuffle} />);
  try {
    expect(screenSession.workBack).toBeNull();
  } finally {
    await mainChat.unmount();
  }

  const taskScreen = await render(
    <GoatBotScreen visible member={shuffle} taskId={ChannelTaskId.make("task-chore")} />,
  );
  try {
    expect(screenSession.workBack).not.toBeNull();
    await act(async () => screenSession.workBack?.());
    expect(keyboard.dismiss).toHaveBeenCalled();
    expect(navigation.goBack).toHaveBeenCalledTimes(1);
  } finally {
    await taskScreen.unmount();
  }
});
