import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act } from "react";
import { Platform } from "react-native";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  bot,
  keyboard,
  list,
  render,
  screenSession,
  setupComposer,
  touches,
  typeInto,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
import { botChatOnScreen } from "../agent-awareness/botChatOnScreen";

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

// The message box is a native editor, which LegendList's keyboardShouldPersistTaps never blurs:
// the chat puts the keyboard away itself on a tap, and the list on a downward drag.
const asked: GoatBotRow = {
  ...bot,
  id: "ask",
  text: "Which cache should the build use?",
  tone: "question",
  options: ["Keep", "Clear"],
  choices: ["Keep", "Clear"],
  answerTaskId: "task-ask",
  answerQuestionId: "q-ask",
};

function feed() {
  const handlers = touches.get("goat-bot-feed");
  if (!handlers) throw new Error("expected touch handlers on the chat feed");
  return handlers;
}
const at = (pageX: number, pageY: number) => ({ nativeEvent: { pageX, pageY } });

beforeEach(() => {
  setupComposer();
  screenSession.rows = [bot];
  screenSession.taskChips = new Map();
  screenSession.shownArgs = [];
  screenSession.releasesWhenHidden = false;
  screenSession.settingsOwnerId = "own-chat";
  touches.clear();
  keyboard.dismiss.mockClear();
  keyboard.editor.blur.mockClear();
  keyboard.editor.focus.mockClear();
});
afterEach(() => {
  Platform.OS = "ios";
});

it("keeps the conversation and the typed draft behind the chat's own model sheet, and releases them on a plain blur", async () => {
  screenSession.releasesWhenHidden = true;
  screenSession.environmentId = "env";
  screenSession.threadId = "bot-thread";
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  try {
    await typeInto(view.container, "한글 입력");
    expect(botChatOnScreen()).toBe("/threads/env/bot-thread");
    // The Reasoning sheet is pushed over the chat: the route is no longer focused.
    const sheet = (coveringOwner: string | null) => ({ routeKey: "goat-bot", coveringOwner });
    await view.rerender(<GoatBotScreen visible={false} ownSheet={sheet("own-chat")} />);
    expect(view.container.textContent).toContain("Could not continue");
    expect(screenSession.shownArgs.at(-1)).toBe(true);
    expect(box()?.value).toBe("한글 입력");
    // Focus-only work stays off under the sheet: the computer still pushes this chat's replies.
    expect(botChatOnScreen()).toBeNull();
    expect(keyboard.editor.focus).not.toHaveBeenCalled();
    // The sheet closes: the same conversation and draft, with no reload in between.
    await view.rerender(<GoatBotScreen visible />);
    expect(screenSession.shownArgs.every(Boolean)).toBe(true);
    expect(view.container.textContent).toContain("Could not continue");
    expect(box()?.value).toBe("한글 입력");
    expect(botChatOnScreen()).toBe("/threads/env/bot-thread");
    // A sheet presented for another chat or conversation does not keep this one drawn.
    await view.rerender(<GoatBotScreen visible={false} ownSheet={sheet("another-chat")} />);
    expect(screenSession.shownArgs.at(-1)).toBe(false);
    expect(view.container.textContent).not.toContain("Could not continue");
    await view.rerender(<GoatBotScreen visible />);
    // Leaving the chat any other way still lets the session release it.
    await view.rerender(<GoatBotScreen visible={false} ownSheet={sheet(null)} />);
    expect(screenSession.shownArgs.at(-1)).toBe(false);
    expect(view.container.textContent).not.toContain("Could not continue");
    expect(botChatOnScreen()).toBeNull();
  } finally {
    await view.unmount();
  }
});

it("puts the keyboard away on a tap on the chat", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchMove?.(at(104, 305));
      feed().onTouchEnd?.(at(104, 305));
    });
    expect(keyboard.editor.blur).toHaveBeenCalledTimes(1);
    expect(keyboard.dismiss).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});

it("puts the keyboard away on a tap on the empty chat too", async () => {
  screenSession.rows = [];
  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchEnd?.(at(100, 300));
    });
    expect(keyboard.editor.blur).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});

it("leaves the keyboard alone on a scroll and on a cancelled touch", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchMove?.(at(100, 309));
      feed().onTouchEnd?.(at(100, 309));
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchCancel?.(at(100, 300));
      feed().onTouchEnd?.(at(100, 300));
    });
    expect(keyboard.editor.blur).not.toHaveBeenCalled();
    expect(keyboard.dismiss).not.toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it("keeps the keyboard a row in the chat asked for, whichever handler runs first", async () => {
  screenSession.rows = [asked];
  const view = await render(<GoatBotScreen visible />);
  const somethingElse = () =>
    view.container.querySelector<HTMLButtonElement>('button[aria-label="Something else"]');
  try {
    expect(somethingElse()).not.toBeNull();
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      somethingElse()?.click();
      feed().onTouchEnd?.(at(100, 300));
    });
    expect(keyboard.editor.focus).toHaveBeenCalledTimes(1);
    expect(keyboard.editor.blur).not.toHaveBeenCalled();
    // Touch end first: the keyboard goes, then the press puts the caret back and the keyboard returns.
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchEnd?.(at(100, 300));
      somethingElse()?.click();
    });
    expect(keyboard.editor.blur).toHaveBeenCalledTimes(1);
    expect(keyboard.editor.focus).toHaveBeenCalledTimes(2);
    expect(keyboard.editor.focus.mock.invocationCallOrder[1]).toBeGreaterThan(
      keyboard.editor.blur.mock.invocationCallOrder[0] ?? Infinity,
    );
    keyboard.editor.blur.mockClear();
    // The next plain tap on the chat puts it away again.
    await act(async () => {
      feed().onTouchStart?.(at(100, 300));
      feed().onTouchEnd?.(at(100, 300));
    });
    expect(keyboard.editor.blur).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});

it("puts the keyboard away when the header opens the bot's home", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () =>
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Chip GOAT Bot"]')?.click(),
    );
    expect(screenSession.homeOpen).toBe(true);
    expect(keyboard.editor.blur).toHaveBeenCalledTimes(1);
    expect(keyboard.dismiss).toHaveBeenCalledTimes(1);
  } finally {
    await view.unmount();
  }
});

it("lets the list put the keyboard away on a drag: interactively on iOS, on drag on Android", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(list.props?.keyboardDismissMode).toBe("interactive");
    expect(list.props?.keyboardShouldPersistTaps).toBe("handled");
    Platform.OS = "android";
    await view.rerender(<GoatBotScreen visible />);
    expect(list.props?.keyboardDismissMode).toBe("on-drag");
  } finally {
    await view.unmount();
  }
});
