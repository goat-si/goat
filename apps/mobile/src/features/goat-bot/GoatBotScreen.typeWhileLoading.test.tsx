/** @vitest-environment jsdom */
import "./goatBotScreenTestHarness";
import { expect, it, vi } from "vite-plus/test";
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
const chatTab = vi.hoisted(() => ({ current: null as string | null }));
vi.mock("./MobileBotChatSwitcher", async (importOriginal) => {
  const real = await importOriginal<typeof import("./MobileBotChatSwitcher")>();
  return {
    ...real,
    useMobileBotChatTabs: () =>
      chatTab.current === null
        ? null
        : { chats: [chatTab.current], selected: chatTab.current, chatThreadId: chatTab.current, supported: true, canReopen: false, busy: false, select: () => {}, open: () => {}, close: () => {}, reopen: () => {} },
  };
});
import { composer, render, screenSession, setupComposer, typeInto } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

it("keeps a connecting draft until the same destination is ready while Send stays disabled", async () => {
  setupComposer();
  composer.canSend = false;
  composer.canType = true;
  screenSession.environmentId = "env";
  screenSession.threadId = "thread";
  screenSession.sending = null;
  screenSession.availability = "connecting";
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  const send = () => view.container.querySelector<HTMLButtonElement>('button[aria-label="Send message"]');
  try {
    expect(box()?.readOnly).toBe(false);
    await typeInto(view.container, "Draft while connecting");
    expect(send()?.disabled).toBe(true);
    composer.canSend = true;
    screenSession.sending = { environmentId: "env", threadId: "thread" };
    screenSession.availability = "ready";
    await view.rerender(<GoatBotScreen visible />);
    expect(box()?.value).toBe("Draft while connecting");
    expect(send()?.disabled).toBe(false);
  } finally { await view.unmount(); setupComposer(); screenSession.sending = undefined; }
});

it("locks the editor on refusal and permission denial", async () => {
  setupComposer();
  composer.canSend = false;
  composer.canType = false;
  screenSession.availability = "offline";
  screenSession.refusedBy = "env";
  const view = await render(<GoatBotScreen visible />);
  try {
    const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
    expect(box()?.readOnly).toBe(true);
    screenSession.refusedBy = null;
    screenSession.availability = "permission";
    await view.rerender(<GoatBotScreen visible />);
    expect(box()?.readOnly).toBe(true);
  } finally { await view.unmount(); setupComposer(); screenSession.refusedBy = null; }
});

it("keeps the editor locked through a reconnect once the draft has a destination, and the draft with it", async () => {
  setupComposer();
  screenSession.send.mockClear();
  screenSession.environmentId = "env";
  screenSession.threadId = "a";
  screenSession.sending = { environmentId: "env", threadId: "a" };
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  try {
    await typeInto(view.container, "Draft for A");
    // The session drops its destination while it reconnects: typing early is only for a draft with no destination yet,
    // so a reconnect never lets new text start for a destination that could come back different.
    composer.canSend = false;
    composer.canType = true;
    screenSession.sending = null;
    await view.rerender(<GoatBotScreen visible />);
    expect(box()?.readOnly).toBe(true);
    expect(box()?.value).toBe("Draft for A");
    // The same destination comes back: the draft is still there and can go.
    composer.canSend = true;
    screenSession.sending = { environmentId: "env", threadId: "a" };
    await view.rerender(<GoatBotScreen visible />);
    expect(box()?.readOnly).toBe(false);
    expect(box()?.value).toBe("Draft for A");
    expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="Send message"]')?.disabled).toBe(false);
    expect(screenSession.send).not.toHaveBeenCalled();
  } finally { await view.unmount(); setupComposer(); screenSession.sending = undefined; }
});

it("never lets a chat picked while the bot is still connecting adopt text typed in another chat", async () => {
  setupComposer();
  screenSession.send.mockClear();
  composer.canSend = false;
  composer.canType = true;
  screenSession.environmentId = "env";
  screenSession.threadId = "a";
  screenSession.sending = null;
  chatTab.current = null;
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  try {
    expect(box()?.readOnly).toBe(false);
    await typeInto(view.container, "Written in the bot's own chat");
    // The person picks another chat before any destination resolved; then that chat becomes the destination.
    chatTab.current = "b";
    await view.rerender(<GoatBotScreen visible />);
    composer.canSend = true;
    screenSession.threadId = "b";
    screenSession.sending = { environmentId: "env", threadId: "b" };
    await view.rerender(<GoatBotScreen visible />);
    expect(box()?.value).not.toContain("Written in the bot's own chat");
    expect(screenSession.send).not.toHaveBeenCalled();
  } finally { await view.unmount(); setupComposer(); screenSession.sending = undefined; chatTab.current = null; }
});

