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
import { act } from "react";
import { offlineRevocation } from "../../connection/offlineRevocation";
import { isComposerAttachmentFileRetained } from "../../lib/composerAttachmentFiles";
import { ChannelTaskId, type BotProfile } from "@goat2/contracts";

const wipe = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("../../connection/revocation-wipe", () => ({ wipeRevokedEnvironment: wipe }));
import { clearDisplayData, installDisplayStore } from "../../persistence/pairedDisplayCache";
import { createMemoryKvBackend } from "../../persistence/hot-shell-store";
import { bot, list, composer, picker, render, screenSession, setupComposer, typeInto } from "./goatBotScreenTestHarness";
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

it.each([false, true])("keeps typing and selection in the confirmed chat through a warm reconnect without sending (pooled=%s)", async (pooled) => {
  screenSession.draftScope = pooled ? { account: "warm", owner: "fleet/1", logicalBot: "a/goat" } : undefined;
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  setupComposer();
  screenSession.send.mockClear();
  list.scrollToEnd.mockClear();
  screenSession.rows = [bot];
  screenSession.environmentId = "env";
  screenSession.threadId = "a";
  screenSession.sending = { environmentId: "env", threadId: "a" };
  screenSession.availability = "ready";
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')!;
  const send = () => view.container.querySelector<HTMLButtonElement>('button[aria-label="Send message"]')!;
  try {
    await typeInto(view.container, "작성 중");
    const input = box();
    const row = view.container.querySelector("[data-row]");
    expect(row).not.toBeNull();
    input.setSelectionRange(1, 2);
    composer.canSend = false;
    composer.canType = true;
    screenSession.sending = null;
    screenSession.availability = "connecting";
    await view.rerender(<GoatBotScreen visible />);
    expect(box()).toBe(input);
    expect([input.selectionStart, input.selectionEnd]).toEqual([1, 2]);
    expect(input.readOnly).toBe(false);
    await typeInto(view.container, "작성 중입니다");
    expect(send().disabled).toBe(true);
    send().click();
    screenSession.environmentId = "other";
    await view.rerender(<GoatBotScreen visible />);
    expect(box().readOnly).toBe(true);
    screenSession.environmentId = "env";
    screenSession.threadId = "older";
    await view.rerender(<GoatBotScreen visible />);
    expect(box().readOnly).toBe(true);
    screenSession.threadId = "a";
    screenSession.sending = { environmentId: "env", threadId: "a" };
    screenSession.availability = "ready";
    composer.canSend = true;
    await view.rerender(<GoatBotScreen visible />);
    expect(box()).toBe(input);
    expect(input.value).toBe("작성 중입니다");
    expect(send().disabled).toBe(false);
    expect(view.container.querySelector("[data-row]")).toBe(row);
    expect(list.scrollToEnd).not.toHaveBeenCalled();
    expect(screenSession.send).not.toHaveBeenCalled();
    composer.canSend = false;
    composer.canType = false;
    screenSession.sending = null;
    screenSession.availability = "offline";
    screenSession.refusedBy = "env";
    await view.rerender(<GoatBotScreen visible />);
    expect(box().value).toBe("");
    expect(box().readOnly).toBe(true);
  } finally {
    screenSession.draftScope = undefined;
    screenSession.refusedBy = null;
    screenSession.availability = "ready";
    await view.unmount();
    setupComposer();
    screenSession.rows = [];
    screenSession.sending = undefined;
  }
});

it("keeps the editor locked when the destination disappears without a connecting state", async () => {
  setupComposer();
  screenSession.send.mockClear();
  screenSession.environmentId = "env";
  screenSession.threadId = "a";
  screenSession.sending = { environmentId: "env", threadId: "a" };
  const view = await render(<GoatBotScreen visible />);
  const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  try {
    await typeInto(view.container, "Draft for A");
    // Missing send metadata alone does not establish that this is a warm reconnect.
    screenSession.availability = "ready";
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


const localFile = {
  type: "file" as const, id: "note", name: "note.txt", fileUri: "file:///documents/note.txt",
  mimeType: "text/plain", sizeBytes: 12,
};

it.each([
  "same", "permission", "revoked", "logout", "other identity", "no identity",
  "other thread", "other host", "other chat", "other bot", "other task", "unlisted during proof",
].flatMap((outcome) => [{ outcome, pooled: false }, { outcome, pooled: true }]).concat({ outcome: "other generation", pooled: true }))(
  "hides a refused draft until verified re-admission ($outcome, pooled=$pooled)",
  async ({ outcome, pooled }) => {
    let identity = ["paired-a"];
    let checking = false;
    const proof = Promise.withResolvers<string[]>();
    const pendingWipe = Promise.withResolvers<void>();
    const stop = installDisplayStore({
      kv: createMemoryKvBackend(), now: Date.now,
      scopes: async () => checking ? proof.promise : identity, seal: async (s) => s, open: async (s) => s,
    });
    setupComposer();
    screenSession.send.mockClear();
    screenSession.draftScope = pooled ? { account: "paired", owner: "fleet/1", logicalBot: "a/goat" } : undefined;
    const home = { environmentId: "env", threadId: "main" };
    Object.assign(screenSession, home, { availability: "ready", refusedBy: null, sending: home });
    const view = await render(<GoatBotScreen visible />);
    let changed = false;
    const draw = () => view.rerender(<GoatBotScreen
      visible
      {...(changed && outcome === "other task" ? { taskId: ChannelTaskId.make("changed") } : {})}
      main={changed && outcome === "other bot" ? { botId: "other" } as BotProfile : null}
    />);
    const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')!;
    const files = () => view.container.querySelector('[aria-label="Attachments"]');
    const press = (label: string) => act(async () => {
      view.container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)?.click();
    });
    try {
      await typeInto(view.container, "다시 보낼 내용");
      await press("Add to message: Photo Library");
      const upload = { ...localFile, fileUri: "file:///documents/old.txt", id: "old", uploadedAttachmentId: "stale" };
      await act(async () => picker.settle?.([localFile, upload]));
      expect(files()).not.toBeNull();
      await press("Add to message: Photo Library");
      const late = picker.settle;
      composer.canSend = false;
      composer.canType = false;
      Object.assign(screenSession, { environmentId: null, threadId: null, sending: null, availability: "offline", refusedBy: "Home" });
      if (outcome === "permission") {
        screenSession.refusedBy = null;
        screenSession.availability = "permission";
      } else {
        await act(async () => clearDisplayData("env", undefined, "connection-refusal"));
      }
      await draw();
      expect(box().readOnly).toBe(true);
      expect(box().value).toBe("");
      expect(files()).toBeNull();
      expect(isComposerAttachmentFileRetained(localFile.fileUri)).toBe(true);
      expect(isComposerAttachmentFileRetained(upload.fileUri)).toBe(false);
      await act(async () => late?.([{ ...localFile, id: "late", fileUri: "file:///documents/late.txt" }]));
      if (outcome === "revoked") await act(async () => clearDisplayData("env"));
      if (outcome === "logout") await act(async () => clearDisplayData());
      if (outcome === "other identity") identity = ["paired-b"];
      if (outcome === "other generation") {
        screenSession.draftScope = { account: "paired", owner: "fleet/2", logicalBot: "a/goat" };
      }
      if (outcome === "no identity") identity = [];
      if (outcome === "other chat") chatTab.current = "other";
      if (outcome === "other task") screenSession.supportsTaskThreads = true;
      changed = true;
      checking = outcome === "unlisted during proof";
      composer.canType = true;
      Object.assign(screenSession, home, { refusedBy: null, availability: "connecting" });
      await draw();
      expect(box().value).toBe("");
      expect(files()).toBeNull();
      if (outcome === "same") expect(box().readOnly).toBe(true);
      const admitted = {
        environmentId: outcome === "other host" ? "other" : "env",
        threadId: outcome === "other thread" ? "new" : "main",
      };
      composer.canSend = true;
      Object.assign(screenSession, admitted, { availability: "ready", sending: admitted });
      await draw();
      expect(screenSession.send).not.toHaveBeenCalled();
      expect(view.container.querySelector('[aria-label="Restore draft"], [aria-label="Move draft here"]')).toBeNull();
      if (checking) {
        expect(box().readOnly).toBe(true);
        wipe.mockReturnValueOnce(pendingWipe.promise);
        let revocation: Promise<void> | undefined;
        await act(async () => {
          revocation = offlineRevocation.refused("env", pooled ? "pooled-phone" : "fixture-phone");
          proof.resolve(["paired-a"]);
        });
        expect(wipe).toHaveBeenCalledWith("env", "ws-4401");
        expect(isComposerAttachmentFileRetained(localFile.fileUri)).toBe(false);
        expect(box().value).toBe("");
        pendingWipe.resolve();
        await revocation;
      }
      if (outcome === "same" || outcome === "permission") {
        expect(box().value).toBe("다시 보낼 내용");
        expect(files()?.getAttribute("data-count")).toBe("1");
        await press("Send message");
        expect(screenSession.send).toHaveBeenCalledExactlyOnceWith("다시 보낼 내용", [localFile]);
      } else {
        expect(box().value).toBe("");
        expect(files()).toBeNull();
        expect(picker.release).toHaveBeenCalledWith([localFile]);
      }
    } finally {
      await view.unmount();
      stop();
      chatTab.current = null;
      screenSession.draftScope = undefined;
      screenSession.supportsTaskThreads = false;
      setupComposer();
      screenSession.refusedBy = null;
      screenSession.sending = undefined;
    }
  },
);

it.each(["same", "same while denied", "rejected", "null", "replaced", "retired"])(
  "keeps a draft hidden while its pre-refusal identity is pending (%s)",
  async (outcome) => {
    const first = Promise.withResolvers<string[]>();
    const scopes = vi.fn(async () => ["pair-a"]).mockReturnValueOnce(first.promise);
    const stop = installDisplayStore({
      kv: createMemoryKvBackend(), now: Date.now, scopes, seal: async s => s, open: async s => s,
    });
    setupComposer();
    screenSession.send.mockClear();
    const home = { environmentId: "env", threadId: "main" };
    Object.assign(screenSession, home, { sending: home, availability: "ready", refusedBy: null });
    const view = await render(<GoatBotScreen visible />);
    const draw = () => view.rerender(<GoatBotScreen visible />);
    const box = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')!;
    const files = () => view.container.querySelector('[aria-label="Attachments"]');
    const retained = () => isComposerAttachmentFileRetained(localFile.fileUri);
    const hidden = () => {
      expect(box().value).toBe("");
      expect(box().readOnly).toBe(true);
      expect(files()).toBeNull();
    };
    try {
      expect(scopes).toHaveBeenCalledExactlyOnceWith("env", true);
      await typeInto(view.container, "로컬 초안");
      await act(async () => {
        view.container.querySelector<HTMLButtonElement>('[aria-label="Add to message: Photo Library"]')!.click();
      });
      await act(async () => picker.settle?.([localFile]));
      expect(files()).not.toBeNull();
      composer.canSend = false;
      Object.assign(screenSession, {
        environmentId: null, threadId: null, sending: null, availability: "offline", refusedBy: "Home",
      });
      await act(async () => clearDisplayData("env", undefined, "connection-refusal"));
      await draw();
      hidden();
      expect(retained()).toBe(true);
      expect(scopes).toHaveBeenCalledOnce();
      if (outcome === "retired") {
        await act(async () => clearDisplayData("env"));
        expect(retained()).toBe(false);
      }
      if (outcome === "same while denied") {
        await act(async () => first.resolve(["pair-a"]));
        hidden();
      }
      if (outcome === "replaced") scopes.mockResolvedValue(["pair-b"]);
      composer.canSend = true;
      Object.assign(screenSession, home, { sending: home, availability: "ready", refusedBy: null });
      await draw();
      if (outcome !== "retired" && outcome !== "same while denied") {
        expect(scopes).toHaveBeenCalledOnce();
        hidden();
        expect(retained()).toBe(true);
      }
      await act(async () => {
        if (outcome === "rejected") first.reject(new Error("Unavailable"));
        else first.resolve(outcome === "null" ? [] : ["pair-a"]);
      });
      expect(screenSession.send).not.toHaveBeenCalled();
      if (outcome.startsWith("same")) {
        expect(scopes).toHaveBeenCalledTimes(2);
        expect(box().value).toBe("로컬 초안");
        expect(box().readOnly).toBe(false);
        expect(files()?.getAttribute("data-count")).toBe("1");
      } else {
        expect(box().value).toBe("");
        expect(files()).toBeNull();
        expect(retained()).toBe(false);
        expect(picker.release).toHaveBeenCalledWith([localFile]);
      }
    } finally {
      first.resolve([]);
      await view.unmount();
      stop();
      setupComposer();
      screenSession.refusedBy = null;
      screenSession.sending = undefined;
    }
    expect(retained()).toBe(false);
  },
);
