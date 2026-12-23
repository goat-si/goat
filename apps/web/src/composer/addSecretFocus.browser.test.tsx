// The Add secret dialog's code loads when it opens. What is pasted before it shows must not land in the message, and closing
// it puts the person back in the message.
import { createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import { BotChat } from "../app/BotChat.tsx";
import { botRow, connectedClient, makeBotCard, mountWithHost } from "../bot-home/botChatTestHarness.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { closeAddSecretDialog } from "./composerSecretUi.ts";

const load = vi.hoisted(() => {
  let open = () => {};
  const gate = new Promise<void>((resolve) => { open = resolve; });
  return { gate, open: () => open() };
});
vi.mock("./ComposerAddSecretDialog.tsx", async (importOriginal) => {
  await load.gate;
  return importOriginal();
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
let unmount = () => {};
afterEach(() => {
  closeAddSecretDialog();
  unmount();
  setWebLocaleForTest(null);
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

const editor = () => document.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
const dialog = () => document.querySelector("[data-add-secret-dialog]");
async function openFromMenu() {
  setWebLocaleForTest("en");
  const card = makeBotCard("t-main");
  const { client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() }));
  unmount = mounted.unmount;
  await expect.poll(editor).not.toBeNull();
  editor().focus();
  await userEvent.keyboard("/secret");
  await expect.poll(() => document.querySelector('[data-composer-item-id][data-highlighted="true"], [data-highlighted="true"]')?.textContent?.toLowerCase()).toContain("secret");
  await userEvent.keyboard("{Enter}");
}

it("takes focus out of the message while the dialog loads and gives it back on close", async () => {
  await openFromMenu();
  await expect.poll(() => editor().contains(document.activeElement)).toBe(false);
  await userEvent.keyboard("hunter2");
  expect(dialog()).toBeNull();
  expect(editor().textContent).not.toContain("hunter2");
  load.open();
  await expect.poll(dialog, { timeout: 15_000 }).not.toBeNull();
  await expect.poll(() => dialog()!.contains(document.activeElement)).toBe(true);
  await userEvent.keyboard("{Escape}");
  await expect.poll(dialog).toBeNull();
  await expect.poll(() => editor().contains(document.activeElement)).toBe(true);
});

it("closes after the composer it was opened from is gone", async () => {
  load.open();
  await openFromMenu();
  await expect.poll(dialog, { timeout: 15_000 }).not.toBeNull();
  const old = editor() as HTMLElement & { editor?: { isDestroyed: boolean } };
  const instance = old.editor!;
  unmount();
  unmount = () => {};
  await expect.poll(() => instance.isDestroyed).toBe(true);
  expect(() => closeAddSecretDialog()).not.toThrow();
});
