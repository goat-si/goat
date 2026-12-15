import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act, type ReactNode } from "react";
import { ChannelTaskId, type BotProfile } from "@goat2/contracts";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { expect, it, vi } from "vite-plus/test";

const storage = vi.hoisted(() => ({ present: true }));
vi.mock("../../native/lazyNativeModules", async (original) => ({
  ...(await original<typeof import("../../native/lazyNativeModules")>()),
  loadFileSystem: async () => ({
    Paths: { document: { uri: "file:///documents" } },
    File: class { exists = storage.present; },
  }),
}));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  bot,
  composer,
  picker,
  render,
  screenSession,
  setupComposer,
  typeInto,
} from "./goatBotScreenTestHarness";
import { clearDisplayData } from "../../persistence/pairedDisplayCache";
import { GoatBotScreen } from "./GoatBotScreen";

// The draft belongs to the bot, task and destination it is written for. Each test re-renders the
// same mounted screen, as a split layout does when another bot or task is selected beside it.
const scout = {
  botId: "scout",
  name: "Scout",
  emoji: "S",
  color: "#2F6FED",
  avatar: null,
  environmentId: "env",
  sessionThreadId: "scout-thread",
  state: "active",
} as unknown as BotProfile;
const file = {
  id: "report",
  type: "file" as const,
  name: "report.pdf",
  mimeType: "application/pdf",
  sizeBytes: 4,
  fileUri: "file:///documents/t3-composer-attachments/report.pdf",
};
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

function setup(destination: { environmentId: string; threadId: string } | null) {
  setupComposer();
  screenSession.rows = [];
  screenSession.taskChips = new Map();
  screenSession.supportsTaskThreads = false;
  screenSession.send.mockClear();
  screenSession.answer.mockClear();
  move(destination);
}

/** Where the session sends; it can send only once it has one, as the real session does. */
function move(destination: { environmentId: string; threadId: string } | null) {
  screenSession.environmentId = destination?.environmentId ?? null;
  screenSession.threadId = destination?.threadId ?? null;
  screenSession.sending = undefined;
  composer.canSend = destination !== null;
}

/** A reconnect before the bot confirms again: history shows the saved reference, nothing sends. */
function unconfirmed(saved: { environmentId: string; threadId: string }) {
  screenSession.environmentId = saved.environmentId;
  screenSession.threadId = saved.threadId;
  screenSession.sending = null;
  composer.canSend = false;
}

async function open(element: ReactNode) {
  const view = await render(element);
  const button = (label: string) =>
    [...view.container.querySelectorAll("button")].find(
      (item) => item.getAttribute("aria-label") === label,
    );
  return {
    view,
    button,
    press: (label: string) => act(async () => button(label)?.click()),
    typed: () =>
      view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')?.value,
    /** New routine goes in only when the box holds no words or files. */
    boxIsEmpty: async () => {
      composer.alert.mockClear();
      await act(async () => button("Add to message: New routine")?.click());
      const empty = composer.alert.mock.calls.length === 0;
      await typeInto(view.container, "");
      return empty;
    },
    close: async () => {
      await view.unmount();
      screenSession.rows = [];
      screenSession.supportsTaskThreads = false;
      move(null);
    },
  };
}

const main = { environmentId: "env", threadId: "main-thread" };

it("text typed for GOAT Bot is cleared when the same chat moves to member Scout, and Send is off", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "For GOAT Bot");
    move({ environmentId: "env", threadId: "scout-thread" });
    await chat.view.rerender(<GoatBotScreen visible member={scout} />);
    expect(chat.typed()).toBe("");
    expect(chat.button("Send message")).toBeUndefined();
    expect(chat.button("Start live voice")).toBeDefined();
  } finally {
    await chat.close();
  }
});

it("moving from task A to task B clears the text and releases the file in the box", async () => {
  setup(main);
  screenSession.supportsTaskThreads = true;
  const chat = await open(<GoatBotScreen visible taskId={ChannelTaskId.make("task-a")} />);
  try {
    await typeInto(chat.view.container, "About task A");
    await act(async () => picker.onPicked?.([file]));
    await chat.view.rerender(<GoatBotScreen visible taskId={ChannelTaskId.make("task-b")} />);
    expect(chat.typed()).toBe("");
    expect(picker.release).toHaveBeenCalledWith([file]);
  } finally {
    await chat.close();
  }
});

it("a different destination for the same bot, as after a Home move or a new confirmation, drops the draft", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "For the old computer");
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    move({ environmentId: "env-2", threadId: "main-thread-2" });
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    expect(picker.release).toHaveBeenCalledWith([file]);
  } finally {
    await chat.close();
  }
});

it("before its destination first resolves the box takes no text, and once it resolves a draft stays", async () => {
  setup(null);
  const chat = await open(<GoatBotScreen visible />);
  const box = () =>
    chat.view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  try {
    expect(chat.typed()).toBe("");
    expect(box()?.readOnly).toBe(true);
    move(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(box()?.readOnly).toBe(false);
    await typeInto(chat.view.container, "Now it can send");
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("Now it can send");
  } finally {
    await chat.close();
  }
});

it("keeps text and files editable in the same direct member editor while the roster suspends Send", async () => {
  setup({ environmentId: "env", threadId: "scout-thread" });
  screenSession.draftScope = { owner: "hub/1", account: "phone", logicalBot: "origin/scout" };
  const screen = (refreshing: boolean) => (
    <GoatBotScreen visible member={scout} directRoster={{ refreshing, isCurrent: () => !refreshing }} />
  );
  const chat = await open(screen(false));
  try {
    await typeInto(chat.view.container, "For Scout");
    await act(async () => picker.onPicked?.([file]));
    const editor = chat.view.container.querySelector('[aria-label="Message GOAT Bot"]');
    composer.canSend = false;
    composer.canType = true;
    await chat.view.rerender(screen(true));
    expect(chat.view.container.querySelector('[aria-label="Message GOAT Bot"]')).toBe(editor);
    expect(chat.typed()).toBe("For Scout");
    await typeInto(chat.view.container, "Still for Scout");
    await chat.press("Send message");
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(picker.release).not.toHaveBeenCalled();
    composer.canSend = true;
    await chat.view.rerender(screen(false));
    expect(chat.typed()).toBe("Still for Scout");
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledExactlyOnceWith("Still for Scout", [file]);
  } finally {
    screenSession.draftScope = undefined;
    await chat.close();
  }
});

it("a draft survives the destination going missing and coming back the same, and a reconfirmed destination", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "Still mine");
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    move(null);
    await chat.view.rerender(<GoatBotScreen visible />);
    // The saved reference shows first, then confirmation reports the same one.
    unconfirmed(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    move(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("Still mine");
    expect(picker.release).not.toHaveBeenCalled();
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledWith("Still mine", [file]);
  } finally {
    await chat.close();
  }
});

it("a reconnect that shows a different saved reference until the bot confirms again keeps the draft", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "Still mine");
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    // A saved reference that lags the confirmed one, as after a failed preferences write.
    unconfirmed({ environmentId: "env", threadId: "older-main-thread" });
    await chat.view.rerender(<GoatBotScreen visible />);
    move(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("Still mine");
    expect(picker.release).not.toHaveBeenCalled();
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledWith("Still mine", [file]);
  } finally {
    await chat.close();
  }
});

it("a re-render for the same bot, task and destination keeps the draft", async () => {
  setup(main);
  screenSession.supportsTaskThreads = true;
  const task = ChannelTaskId.make("task-a");
  const chat = await open(<GoatBotScreen visible taskId={task} taskTitle="Old title" />);
  try {
    await typeInto(chat.view.container, "Keep me");
    await chat.view.rerender(<GoatBotScreen visible taskId={task} taskTitle="New title" />);
    expect(chat.typed()).toBe("Keep me");
  } finally {
    await chat.close();
  }
});

it("a pick that answered just before the switch joined the old draft, and the switch releases it; the same file can then join the new chat", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    move({ environmentId: "env", threadId: "scout-thread" });
    await chat.view.rerender(<GoatBotScreen visible member={scout} />);
    expect(picker.release).toHaveBeenCalledWith([file]);
    expect(await chat.boxIsEmpty()).toBe(true);
    // The same file id again, now in Scout's chat: accepted, so the old one no longer counts.
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    expect(await chat.boxIsEmpty()).toBe(false);
  } finally {
    await chat.close();
  }
});

it("Send right after the destination changed sends nothing written for the old one", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "Meant for the old computer");
    await chat.press("Add to message: Photo Library");
    await act(async () => picker.settle?.([file]));
    move({ environmentId: "env-2", threadId: "main-thread-2" });
    await chat.view.rerender(<GoatBotScreen visible />);
    await chat.press("Send message");
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(picker.release).toHaveBeenCalledWith([file]);
    await typeInto(chat.view.container, "Fresh");
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledWith("Fresh", []);
  } finally {
    await chat.close();
  }
});

it("a typed answer still answers its question after a reconnect whose saved reference lacks that question", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  screenSession.rows = [asked];
  await chat.view.rerender(<GoatBotScreen visible />);
  try {
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    await typeInto(chat.view.container, "Keep it");
    unconfirmed({ environmentId: "env", threadId: "older-main-thread" });
    screenSession.rows = [];
    await chat.view.rerender(<GoatBotScreen visible />);
    move(main);
    screenSession.rows = [asked];
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.view.container.querySelector('[aria-label^="Answering: "]')).not.toBeNull();
    await chat.press("Send message");
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(screenSession.answer).toHaveBeenCalledWith("Keep it", "task-ask", "q-ask");
  } finally {
    await chat.close();
  }
});

it("a question that closed during a reconnect keeps its chip while nothing can send, then ends answering and the words stay", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  screenSession.rows = [asked];
  await chat.view.rerender(<GoatBotScreen visible />);
  const chip = () => chat.view.container.querySelector('[aria-label^="Answering: "]');
  try {
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    await typeInto(chat.view.container, "Keep it");
    unconfirmed({ environmentId: "env", threadId: "older-main-thread" });
    screenSession.rows = [];
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chip()).not.toBeNull();
    move(main);
    // The task's record says the question took an answer; its row shows it closed.
    screenSession.taskChips = new Map([
      ["task-ask", { answeredQuestions: [{ questionId: "q-ask" }] }],
    ]);
    screenSession.rows = [{ ...asked, options: [], choices: [] }];
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chip()).toBeNull();
    expect(chat.typed()).toBe("Keep it");
    await chat.press("Send message");
    expect(screenSession.answer).not.toHaveBeenCalled();
    expect(screenSession.send).toHaveBeenCalledWith("Keep it", []);
  } finally {
    await chat.close();
  }
});

it("answering ends and its typed answer clears when the destination changes, even with the same question still listed", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  screenSession.rows = [asked];
  await chat.view.rerender(<GoatBotScreen visible />);
  try {
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    expect(chat.view.container.querySelector('[aria-label^="Answering: "]')).not.toBeNull();
    await typeInto(chat.view.container, "Keep it");
    move({ environmentId: "env-2", threadId: "main-thread-2" });
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.view.container.querySelector('[aria-label^="Answering: "]')).toBeNull();
    expect(chat.typed()).toBe("");
    await typeInto(chat.view.container, "A new message");
    await chat.press("Send message");
    expect(screenSession.answer).not.toHaveBeenCalled();
    expect(screenSession.send).toHaveBeenCalledWith("A new message", []);
  } finally {
    await chat.close();
  }
});

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

it("a typed answer keeps answering when sending comes back before the history, and Send answers it (#3405)", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  screenSession.rows = [asked];
  await chat.view.rerender(<GoatBotScreen visible />);
  const chip = () => chat.view.container.querySelector('[aria-label^="Answering: "]');
  try {
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    await typeInto(chat.view.container, "Keep it");
    unconfirmed({ environmentId: "env", threadId: "older-main-thread" });
    screenSession.rows = [];
    await chat.view.rerender(<GoatBotScreen visible />);
    // Confirmed again: sending is back, the history is not.
    move(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chip()).not.toBeNull();
    await chat.press("Send message");
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(screenSession.answer).toHaveBeenCalledWith("Keep it", "task-ask", "q-ask");
  } finally {
    await chat.close();
  }
});

it("a typed answer still answers once the history comes back after sending did (#3405)", async () => {
  setup(main);
  const chat = await open(<GoatBotScreen visible />);
  screenSession.rows = [asked];
  await chat.view.rerender(<GoatBotScreen visible />);
  try {
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    await typeInto(chat.view.container, "Keep it");
    unconfirmed({ environmentId: "env", threadId: "older-main-thread" });
    screenSession.rows = [];
    await chat.view.rerender(<GoatBotScreen visible />);
    move(main);
    await chat.view.rerender(<GoatBotScreen visible />);
    screenSession.rows = [asked];
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.view.container.querySelector('[aria-label^="Answering: "]')).not.toBeNull();
    await chat.press("Send message");
    expect(screenSession.answer).toHaveBeenCalledWith("Keep it", "task-ask", "q-ask");
  } finally {
    await chat.close();
  }
});

it("parks an elected owner's text and files through disconnect, account change and A to B to A", async () => {
  setup(main);
  const a = { owner: "cluster/A/1", account: "first", logicalBot: "origin/goat" };
  screenSession.draftScope = a;
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "For A");
    await act(async () => picker.onPicked?.([file]));
    move(null);
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    expect(picker.release).not.toHaveBeenCalled();
    move({ environmentId: "B", threadId: "bot" });
    screenSession.draftScope = { ...a, owner: "cluster/B/2" };
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    expect(chat.button("Restore draft")).toBeUndefined();
    expect(chat.button("Move draft here")).toBeDefined();
    await chat.press("Send message");
    expect(screenSession.send).not.toHaveBeenCalled();
    move(main);
    screenSession.draftScope = { ...a, account: "second" };
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.button("Restore draft")).toBeUndefined();
    expect(chat.button("Move draft here")).toBeUndefined();
    screenSession.draftScope = a;
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    await chat.press("Restore draft");
    expect(chat.typed()).toBe("For A");
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledWith("For A", [file]);
  } finally {
    screenSession.draftScope = undefined;
    await chat.close();
  }
});

it("keeps a resolving draft separate and requires a deliberate move even on the same thread", async () => {
  setup(null);
  composer.canType = true;
  screenSession.draftScope = { owner: "pending", account: "early", logicalBot: "origin/goat" };
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "Not assigned");
    move(main);
    screenSession.draftScope = { ...screenSession.draftScope, owner: "cluster/A/3" };
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    await chat.press("Move draft here");
    expect(chat.typed()).toBe("Not assigned");
    expect(screenSession.send).not.toHaveBeenCalled();
    screenSession.draftScope = { ...screenSession.draftScope, owner: "cluster/A/4" };
    await chat.view.rerender(<GoatBotScreen visible />);
    expect(chat.typed()).toBe("");
    expect(chat.button("Restore draft")).toBeUndefined();
  } finally {
    screenSession.draftScope = undefined;
    await chat.close();
  }
});

it("parks a pick still being read, and reports a lost file without sending or dropping the text", async () => {
  setup(main);
  const a = { owner: "A", account: "picker", logicalBot: "origin/goat" };
  screenSession.draftScope = a;
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "From the picker");
    await chat.press("Add to message: Photo Library");
    screenSession.draftScope = { ...a, owner: "B" };
    await chat.view.rerender(<GoatBotScreen visible />);
    await act(async () => picker.settle?.([file]));
    expect(picker.release).not.toHaveBeenCalled();
    expect(chat.button("Send message")).toBeUndefined();
    screenSession.draftScope = a;
    await chat.view.rerender(<GoatBotScreen visible />);
    storage.present = false;
    await chat.press("Restore draft");
    expect(chat.view.container.textContent).toContain("File missing");
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(picker.release).not.toHaveBeenCalled();
    storage.present = true;
    await chat.press("Restore draft");
    expect(chat.typed()).toBe("From the picker");
    await chat.press("Send message");
    expect(screenSession.send).toHaveBeenCalledWith("From the picker", [file]);
  } finally {
    storage.present = true;
    screenSession.draftScope = undefined;
    await chat.close();
  }
});

it.each(["logout", "pairing", "prior owner"])(
  "never parks a mounted unresolved draft after %s retirement",
  async (boundary) => {
    const pending = { owner: "pending", account: boundary, logicalBot: "origin/goat" };
    setup(boundary === "prior owner" ? main : null);
    composer.canType = true;
    screenSession.draftScope = boundary === "prior owner" ? { ...pending, owner: "A" } : pending;
    const chat = await open(<GoatBotScreen visible />);
    try {
      if (boundary === "prior owner") {
        move(null);
        screenSession.draftScope = pending;
        await chat.view.rerender(<GoatBotScreen visible />);
      }
      await typeInto(chat.view.container, "Unconfirmed draft");
      expect(chat.typed()).toBe("Unconfirmed draft");
      await act(async () => clearDisplayData(boundary === "logout" ? undefined : "replacement"));
      expect(chat.typed()).toBe("");
      move(main);
      screenSession.draftScope = { ...pending, owner: "B" };
      await chat.view.rerender(<GoatBotScreen visible />);
      expect(chat.typed()).toBe("");
      expect(chat.button("Restore draft")).toBeUndefined();
      expect(chat.button("Move draft here")).toBeUndefined();
      expect(screenSession.send).not.toHaveBeenCalled();
    } finally {
      screenSession.draftScope = undefined;
      await chat.close();
    }
  },
);
