import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act, type ReactElement } from "react";
import type { BotProfile } from "@goat2/contracts";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  bot,
  composer,
  models,
  picker,
  render,
  screenSession,
  setupComposer,
  triggers,
  typeInto,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

// The coding thread's composer parts (ThreadComposer) in one glass surface of two rows: the message
// box, then +, the model control, the mic and Send. These pin that layout in the bot's chat.
const mainMenu = {
  label: "GPT-6.1 Terra",
  accessibilityLabel: "GOAT Bot model: GPT-6.1 Terra",
  items: [],
  disabled: false,
  select: vi.fn(),
};
const file = {
  id: "report",
  type: "file" as const,
  name: "report.pdf",
  mimeType: "application/pdf",
  sizeBytes: 4,
  fileUri: "file:///documents/report.pdf",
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

async function open(element: ReactElement, rows: GoatBotRow[] = []) {
  setupComposer();
  screenSession.rows = rows;
  screenSession.taskChips = new Map();
  screenSession.send.mockClear();
  const view = await render(element);
  const surface = () => view.container.querySelector('[data-testid="goat-bot-composer-surface"]');
  const labels = () =>
    [...(surface()?.querySelectorAll("button") ?? [])]
      .map((item) => item.getAttribute("aria-label"))
      .filter(
        (label) =>
          label !== null &&
          !label.includes(": Photo") &&
          !label.includes(": Take") &&
          !label.includes(": New"),
      );
  const send = () => surface()?.querySelector<HTMLButtonElement>('button[aria-label="Send message"]');
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  return { view, surface, labels, send, box };
}

it("puts the message box, +, the model control, the mic and Live in one glass surface", async () => {
  models.main = mainMenu;
  screenSession.sending = { environmentId: "env", threadId: "bot" };
  const chat = await open(<GoatBotScreen visible />);
  try {
    expect(chat.surface()).not.toBeNull();
    expect(chat.surface()?.contains(chat.box() ?? null)).toBe(true);
    expect(chat.labels()).toEqual([
      "Add to message",
      // The + menu's session actions (#5215) sit after its attach and routine actions.
      "Add to message: Reset session",
      "Add to message: Reset bot memory",
      mainMenu.accessibilityLabel,
      "Start dictation",
      "Start live voice",
    ]);
    // The model control is the coding composer's inline control, compact icon-only on a 1-line row.
    const model = chat.surface()?.querySelector('button[aria-label="' + mainMenu.accessibilityLabel + '"]');
    expect(model?.getAttribute("data-class")).toContain("rounded-xl");
    expect(model?.textContent).toBe("");
  } finally {
    models.main = null;
    screenSession.sending = undefined;
    await chat.view.unmount();
  }
});

it("keeps Send in place, neutral and disabled while the box is empty, then sends the draft and clears it", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    expect(chat.send()?.disabled).toBe(true);
    expect(chat.send()?.querySelector("div")?.getAttribute("data-class")).toContain("bg-primary/15");
    await typeInto(chat.view.container, "Hello");
    expect(chat.send()?.disabled).toBe(false);
    expect(chat.send()?.querySelector("div")?.getAttribute("data-class")).toContain("bg-composer-send");
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledWith("Hello", []);
    expect(chat.box()?.value).toBe("");
    expect(chat.send()?.disabled).toBe(true);
  } finally {
    await chat.view.unmount();
  }
});

it("tells the editor each Send replaced the box, so a clear wins over keystrokes it has not drawn", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    const revision = () => chat.box()?.getAttribute("data-replace-revision");
    await typeInto(chat.view.container, "네");
    const typed = revision();
    await act(async () => chat.send()?.click());
    expect(chat.box()?.value).toBe("");
    const firstSend = revision();
    expect(firstSend).not.toBe(typed);
    // Send keeps typing made after it that the editor has not reported yet.
    expect(chat.box()?.getAttribute("data-replace-keeps-typing")).toBe("true");
    // The same text sent again is a new replacement too: the box was empty before both sends.
    await typeInto(chat.view.container, "네");
    expect(revision()).toBe(firstSend);
    await act(async () => chat.send()?.click());
    expect(chat.box()?.value).toBe("");
    expect(revision()).not.toBe(firstSend);
  } finally {
    await chat.view.unmount();
  }
});

it("draws a member's composer in the theme's neutrals, never its color", async () => {
  const scout = {
    botId: "scout",
    role: "member",
    name: "Scout",
    color: "#2F6FED",
    avatar: null,
    environmentId: "env",
    sessionThreadId: "scout-thread",
    state: "active",
  } as unknown as BotProfile;
  const chat = await open(<GoatBotScreen visible member={scout} />);
  try {
    await typeInto(chat.view.container, "Hi Scout");
    expect(chat.surface()?.innerHTML).not.toMatch(/2F6FED/i);
    expect(chat.send()?.querySelector("div")?.getAttribute("data-class")).toContain("bg-composer-send");
  } finally {
    await chat.view.unmount();
  }
});

it("shows picked files inside the surface and keeps the answering chip above it", async () => {
  const chat = await open(<GoatBotScreen visible />, [asked]);
  try {
    await act(async () => picker.onPicked?.([file]));
    const strip = chat.view.container.querySelector('[aria-label="Attachments"]');
    expect(chat.surface()?.contains(strip)).toBe(true);
    await act(async () =>
      chat.view.container
        .querySelector('button[aria-label="Something else"]')
        ?.dispatchEvent(new MouseEvent("click", { bubbles: true })),
    );
    const chip = chat.view.container.querySelector('[aria-label^="Answering: "]');
    expect(chip).not.toBeNull();
    expect(chat.surface()?.contains(chip)).toBe(false);
    const surface = chat.surface();
    if (!chip || !surface) throw new Error("expected the chip and the surface");
    expect(chip.compareDocumentPosition(surface) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  } finally {
    await chat.view.unmount();
  }
});

it("fills the empty composer from a starter chip without overwriting existing user text", async () => {
  const chat = await open(<GoatBotScreen visible />, []);
  try {
    const starter = chat.view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Research & summarize"]',
    );
    expect(starter).not.toBeNull();
    await act(async () => starter?.click());
    expect(chat.box()?.value).toBe("Research and summarize ");

    // With text already in the box, tapping another starter keeps the user's draft intact.
    await typeInto(chat.view.container, "My existing note");
    const codingStarter = chat.view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Start a coding task"]',
    );
    expect(codingStarter).not.toBeNull();
    await act(async () => codingStarter?.click());
    expect(chat.box()?.value).toBe("My existing note");
  } finally {
    await chat.view.unmount();
  }
});

it("adds an image pasted into the box to the message, inside the surface, and sends it", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    expect(chat.view.container.querySelector('[aria-label="Attachments"]')).toBeNull();
    await act(async () => picker.paste?.(["file:///paste/screenshot.png"]));
    expect(picker.pasted).toEqual([["file:///paste/screenshot.png"]]);
    const strip = chat.view.container.querySelector('[aria-label="Attachments"]');
    expect(chat.surface()?.contains(strip)).toBe(true);
    expect(strip?.getAttribute("data-count")).toBe("1");
    // An image alone is a message.
    expect(chat.send()?.disabled).toBe(false);
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledWith(
      "",
      [expect.objectContaining({ type: "image", mimeType: "image/png" })],
    );
    expect(chat.view.container.querySelector('[aria-label="Attachments"]')).toBeNull();
  } finally {
    await chat.view.unmount();
  }
});

it("takes no pasted image where the chat takes no files or no messages, and deletes its copies", async () => {
  setupComposer();
  composer.support = null;
  screenSession.rows = [];
  const noFiles = await render(<GoatBotScreen visible />);
  try {
    await act(async () => picker.paste?.(["file:///paste/screenshot.png"]));
    expect(picker.pasted).toEqual([]);
    expect(picker.discarded).toEqual([["file:///paste/screenshot.png"]]);
    expect(noFiles.container.querySelector('[aria-label="Attachments"]')).toBeNull();
  } finally {
    await noFiles.unmount();
  }
  setupComposer();
  composer.canSend = false;
  const closed = await render(<GoatBotScreen visible />);
  try {
    await act(async () => picker.paste?.(["file:///paste/screenshot.png"]));
    expect(picker.pasted).toEqual([]);
    expect(picker.discarded).toEqual([["file:///paste/screenshot.png"]]);
    expect(closed.container.querySelector('[aria-label="Attachments"]')).toBeNull();
  } finally {
    await closed.unmount();
  }
});

it("waits for a pasted image still being read before it sends the message", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    picker.holdPaste = true;
    await typeInto(chat.view.container, "Here is the error");
    await act(async () => picker.paste?.(["file:///paste/slow.png"]));
    // The image belongs to this message: Send waits for it.
    expect(chat.send()?.disabled).toBe(true);
    await act(async () => chat.send()?.click());
    expect(screenSession.send).not.toHaveBeenCalled();
    await act(async () => picker.settlePaste?.());
    expect(chat.send()?.disabled).toBe(false);
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledWith("Here is the error", [
      expect.objectContaining({ type: "image" }),
    ]);
  } finally {
    await chat.view.unmount();
  }
});

it("suggests skills on $ in the bot chat, and sends $skill, a thread link and an unknown /command as the text typed", async () => {
  triggers.sources = {
    skills: [
      { name: "dev-design", description: "UI design", path: "/s/dev-design", enabled: true },
      { name: "loop", description: "Completion loops", path: "/s/loop", enabled: true },
    ],
    threads: [],
    machines: [],
    providerCommands: [],
  } as unknown as NonNullable<typeof triggers.sources>;
  const chat = await open(<GoatBotScreen visible />);
  const tray = () => chat.view.container.querySelector('[data-testid="goat-bot-suggest-tray"]');
  try {
    // The idle box has no tray.
    expect(tray()).toBeNull();
    await act(async () => chat.box()?.focus());
    await typeInto(chat.view.container, "$de");
    const pick = chat.view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Insert $dev-design"]',
    );
    expect(pick).not.toBeNull();
    await act(async () => pick?.click());
    expect(chat.box()?.value).toBe("$dev-design ");
    expect(tray()).toBeNull();

    const message = "$dev-design check [Main](goat-thread://v1/thr-main) then /foo bar";
    await typeInto(chat.view.container, message);
    expect(chat.send()?.disabled).toBe(false);
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledWith(message, []);
    expect(chat.box()?.value).toBe("");

    // An unknown command alone sends too: nothing on the phone refuses it.
    await typeInto(chat.view.container, "/foo");
    expect(tray()).toBeNull();
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenLastCalledWith("/foo", []);
  } finally {
    triggers.sources = null;
    await chat.view.unmount();
  }
});

it("explains the 64 KB UTF-8 limit and disables Send for oversized drafts including multi-byte Korean (#5823)", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    // 22,000 Hangul chars = 66,000 UTF-8 bytes (> 65,536), even though UTF-16 length is 22,000.
    const oversizedKorean = "가".repeat(22_000);
    await typeInto(chat.view.container, oversizedKorean);
    expect(chat.send()?.disabled).toBe(true);
    expect(chat.view.container.textContent).toContain("64 KB");
    await act(async () => chat.send()?.click());
    expect(screenSession.send).not.toHaveBeenCalled();

    // Trimming within 64 KiB clears the alert and re-enables Send.
    await typeInto(chat.view.container, "가".repeat(100));
    expect(chat.send()?.disabled).toBe(false);
    expect(chat.view.container.textContent).not.toContain("64 KB max");
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledWith("가".repeat(100), []);
  } finally {
    await chat.view.unmount();
  }
});

it("Edit on a failed 64 KB message moves it into the composer and discards the failed row only when accepted (#5823)", async () => {
  screenSession.discardInput.mockClear();
  const oversized = "a".repeat(66_000);
  const failedRow: GoatBotRow = {
    kind: "user",
    id: "failed-1",
    sendKey: "k-big",
    requestKey: null,
    text: oversized,
    createdAt: "2026-12-13T01:00:00Z",
    delivery: {
      state: "failed",
      clientKey: "k-big",
      rejectionReason: "message is larger than 64 KB",
    },
    firstInGroup: true,
    groupPosition: "single",
    showReceipt: false,
  };
  const chat = await open(<GoatBotScreen visible />, [failedRow]);
  try {
    const editButton = () =>
      [...chat.view.container.querySelectorAll("button")].find((b) => b.textContent === "Edit");
    expect(editButton()).toBeDefined();
    expect(
      [...chat.view.container.querySelectorAll("button")].find((b) => b.textContent === "Retry"),
    ).toBeUndefined();

    // When composer already has text, draft() refuses and does not discard the failed row.
    await typeInto(chat.view.container, "existing draft");
    await act(async () => editButton()?.click());
    expect(screenSession.discardInput).not.toHaveBeenCalled();
    expect(chat.box()?.value).toBe("existing draft");

    // Once composer is cleared, Edit loads the oversized text into the box and discards the failed row.
    await typeInto(chat.view.container, "");
    await act(async () => editButton()?.click());
    expect(screenSession.discardInput).toHaveBeenCalledWith("k-big");
    expect(chat.box()?.value).toBe(oversized);
    expect(chat.send()?.disabled).toBe(true);
  } finally {
    await chat.view.unmount();
  }
});

it("docks the active bot's questions above its composer and releases them when hidden", async () => {
  setupComposer();
  screenSession.environmentId = "main";
  screenSession.threadId = "bot-thread";
  const Questions = ({ threadId, environmentId }: { threadId: string; environmentId: string }) =>
    <div>{environmentId}/{threadId} choices</div>;
  const view = await render(<GoatBotScreen visible questionCards={Questions} />);
  try {
    expect(view.container.textContent).toContain("main/bot-thread choices");
    await view.rerender(<GoatBotScreen visible={false} questionCards={Questions} />);
    expect(view.container.textContent).not.toContain("choices");
  } finally {
    await view.unmount();
  }
});

it("accepts only one submit per draft even when two native actions reach the same render", async () => {
  const chat = await open(<GoatBotScreen visible />);
  try {
    await typeInto(chat.view.container, "Same words");
    const button = chat.send()!;
    await act(async () => {
      button.click();
      button.click();
    });
    expect(screenSession.send).toHaveBeenCalledOnce();
    expect(chat.box()?.value).toBe("");
    await typeInto(chat.view.container, "Same words");
    await act(async () => chat.send()?.click());
    expect(screenSession.send).toHaveBeenCalledTimes(2);
  } finally {
    await chat.view.unmount();
  }
});
