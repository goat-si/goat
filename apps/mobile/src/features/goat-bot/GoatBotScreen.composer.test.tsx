import "./goatBotScreenTestHarness";
import { act, type ReactElement } from "react";
import type { BotProfile } from "@goat/contracts";
import type { GoatBotRow } from "@goat/client-runtime/goatBot";
import { expect, it, vi } from "vite-plus/test";

import {
  bot,
  models,
  picker,
  render,
  screenSession,
  setupComposer,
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
      .filter((label) => label !== null && !label.includes(": Photo") && !label.includes(": New"));
  const send = () => surface()?.querySelector<HTMLButtonElement>('button[aria-label="Send message"]');
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  return { view, surface, labels, send, box };
}

it("puts the message box, +, the model control, the mic and Send in one glass surface", async () => {
  models.main = mainMenu;
  screenSession.sending = { environmentId: "env", threadId: "bot" };
  const chat = await open(<GoatBotScreen visible />);
  try {
    expect(chat.surface()).not.toBeNull();
    expect(chat.surface()?.contains(chat.box() ?? null)).toBe(true);
    expect(chat.labels()).toEqual([
      "Add to message",
      mainMenu.accessibilityLabel,
      "Start dictation",
      "Send message",
    ]);
    // The model control is the coding composer's inline control, not a bordered pill of its own.
    const model = chat.surface()?.querySelector('button[aria-label="' + mainMenu.accessibilityLabel + '"]');
    expect(model?.getAttribute("data-class")).toContain("rounded-xl");
    expect(model?.textContent).toContain(mainMenu.label);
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
