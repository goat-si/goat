import "./goatBotScreenTestHarness";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));

import { botChatOnScreen, resetBotChatOnScreenForTests } from "../agent-awareness/botChatOnScreen";
import { GoatBotScreen } from "./GoatBotScreen";
import { render, screenSession, setupComposer } from "./goatBotScreenTestHarness";

it("marks the bot conversation in front while the chat is focused, and only then", async () => {
  resetBotChatOnScreenForTests();
  setupComposer();
  screenSession.environmentId = "env";
  screenSession.threadId = "bot-thread";
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(botChatOnScreen()).toBe("/threads/env/bot-thread");
    // Another chat tab of the bot: the conversation in front follows it.
    screenSession.threadId = "bot-thread-2";
    await view.rerender(<GoatBotScreen visible />);
    expect(botChatOnScreen()).toBe("/threads/env/bot-thread-2");
    // The bot screen is covered by another screen.
    await view.rerender(<GoatBotScreen visible={false} />);
    expect(botChatOnScreen()).toBeNull();
    // The app is in the background.
    await view.rerender(<GoatBotScreen visible foreground={false} />);
    expect(botChatOnScreen()).toBeNull();
    await view.rerender(<GoatBotScreen visible />);
    expect(botChatOnScreen()).toBe("/threads/env/bot-thread-2");
  } finally {
    await view.unmount();
  }
  expect(botChatOnScreen()).toBeNull();
});
