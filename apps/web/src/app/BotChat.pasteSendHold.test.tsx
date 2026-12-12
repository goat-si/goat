// @vitest-environment jsdom
// #5628: a bot chat send that waits on the dock (the host declining an open approval) names the pasted-text upload staged
// for its chip. Opening another chat and coming back mounts a new composer on the same draft while that send still waits:
// removing the chip there must not let the upload go and Enter there must not start a second send. Once the first send
// settles its upload either went out with the message or, when the host refused, is let go.
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { __resetComposerDraftStoreForTests, getComposerDraft, setComposerDraft } from "../composer/composerDraftStore.ts";
import { createLargePasteChip } from "../composer/largePaste.ts";
import {
  __releaseComposerAttachmentDraftsForTests,
  composerAttachmentDraftKey,
  readComposerAttachmentDraft,
  writeComposerAttachmentDraft,
} from "../composerAttachmentDrafts.ts";
import type { ComposerFileAttachment } from "../composerDraftStore.ts";
import { readAttachmentUpload, useAttachmentUploadStore } from "../lib/attachmentUploadQueue.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import { BotChat } from "./BotChat.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  readonly uploadHttpBase = "http://127.0.0.1:4100";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(): () => void {
    return () => {};
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
  close(): void {}
}

const DRAFT_KEY = "bot:main";
const UPLOAD_ID = "paste-upload-1";
const ATTACHMENT_ID = "att-paste-1";
const AT = "2026-12-13T10:00:00.000Z";

const card = {
  id: "t-bot",
  kind: "bot",
  title: "GOAT",
  projectId: null,
  botId: "main",
  parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null,
  status: "running",
  needsYou: { kind: "approval", summary: "Run the build?" },
  latestAnswerExcerpt: "",
  children: { running: 0, waiting: 0, total: 0 },
  followUpMode: "followup",
  archivedAt: null,
  updatedAt: AT,
  epoch: "e1",
  appliedSeq: 2,
  cardSeq: 1,
} as unknown as ThreadCard;

const bot = {
  botId: "main",
  name: "GOAT",
  role: "chief",
  purpose: "",
  threadId: "t-bot",
  card,
  state: "working",
  needsYou: true,
  unread: false,
  children: { running: 0, waiting: 0, total: 0 },
  face: { color: "black", eyeStyle: "dot", mouthStyle: "smile" },
  defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
  updatedAt: AT,
};

let host: HTMLDivElement;
let root: Root;
let restoreSettings: { [Symbol.dispose](): void } | null = null;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
  window.matchMedia = vi.fn().mockImplementation((q: string) => ({
    matches: false,
    media: q,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  restoreSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, followUpBehavior: "queue", sendShortcut: "enter" });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  restoreSettings?.[Symbol.dispose]();
  __releaseComposerAttachmentDraftsForTests();
  useAttachmentUploadStore.setState({ uploadsByImageId: {} });
  __resetComposerDraftStoreForTests({ clearStorage: true });
  resetKeptRequestDocksForTests();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function render(client: HostClient, node: ReactNode): void {
  act(() => {
    root.render(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(AT), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(ProvidersProvider, { port: null } as unknown as React.ComponentProps<typeof ProvidersProvider>, node),
      ),
    );
  });
}

const chat = () => createElement(BotChat, { bot, onOpenTask: vi.fn() } as unknown as React.ComponentProps<typeof BotChat>);

/** A bot chat whose draft holds "Ship it" and a pasted-text chip with a ready staged upload, under an open approval. */
function openChatWithStagedPaste() {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage() } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  const cardsSubId = cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "";
  transport.emit({ type: "card_changed", subId: cardsSubId, card });
  transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);

  const chip = createLargePasteChip("log line\n".repeat(4000), { id: "paste-chip-1" });
  setComposerDraft(DRAFT_KEY, { text: "Ship it", largePastes: [chip] });
  const uploadKey = composerAttachmentDraftKey(DRAFT_KEY, "t-bot", null);
  const attachment = { type: "file", id: UPLOAD_ID, name: chip.fileName, mimeType: "text/plain;charset=utf-8", sizeBytes: chip.text.length, file: null } as unknown as ComposerFileAttachment;
  writeComposerAttachmentDraft(client, uploadKey, [{ attachment, pasteChipId: chip.id }]);
  useAttachmentUploadStore.setState({
    uploadsByImageId: { [UPLOAD_ID]: { status: "ready", environmentId: GOAT2_ENVIRONMENT_ID, attachmentId: ATTACHMENT_ID } },
  });

  render(client, chat());
  const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t-bot");
  const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
  act(() => {
    transport.emit({ type: "thread_event", subId, threadId: "t-bot", line: { v: 1, seq: 1, at: AT, type: "run.started", runId: "r1", inputIds: ["in-0"] } } as unknown as HostFrame);
    transport.emit({ type: "thread_event", subId, threadId: "t-bot", line: { v: 1, seq: 2, at: AT, type: "request.opened", requestId: "req-a", runId: "r1", itemId: null, kind: "approval", summary: "Run the build?" } } as unknown as HostFrame);
    transport.emit({ type: "thread_caught_up", subId, threadId: "t-bot", cursor: { epoch: "e1", seq: 2 } } as unknown as HostFrame);
  });

  const staged = () => readComposerAttachmentDraft(client, uploadKey).filter((entry) => entry.pasteChipId === chip.id);
  const declines = () => transport.sent.filter((f) => f.type === "resolve_request") as Array<ClientFrame & { readonly reqId: string }>;
  const sends = () => transport.sent.filter((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");
  const pressEnter = async () => {
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
  };
  /** Opening another chat unmounts this one; coming back mounts a new composer on the same draft. */
  const leaveAndComeBack = () => {
    render(client, createElement("div"));
    render(client, chat());
  };
  const removeChip = () => {
    const remove = host.querySelector<HTMLElement>('[data-large-paste-remove="' + chip.id + '"]');
    expect(remove, "the remounted composer shows the chip").not.toBeNull();
    act(() => remove!.click());
  };
  const answer = async (frame: Record<string, unknown>) => {
    await act(async () => {
      transport.emit({ type: "command_result", reqId: declines()[0]!.reqId, ...frame } as unknown as HostFrame);
      await Promise.resolve();
      await Promise.resolve();
    });
  };
  return { client, chip, staged, declines, sends, pressEnter, leaveAndComeBack, removeChip, answer };
}

it("keeps a waiting send's upload through a remount and sends it once the host declined the approval", async () => {
  const chat = openChatWithStagedPaste();
  await chat.pressEnter();
  expect(chat.declines()).toHaveLength(1);
  expect(chat.sends()).toHaveLength(0);

  chat.leaveAndComeBack();
  chat.removeChip();
  expect(getComposerDraft(DRAFT_KEY).largePastes).toEqual([]);
  // The waiting send names this upload: it stays staged and ready.
  expect(chat.staged()).toHaveLength(1);
  expect(readAttachmentUpload(UPLOAD_ID)).toMatchObject({ status: "ready", attachmentId: ATTACHMENT_ID });
  // Enter in the new composer starts no second send while the first one waits.
  await chat.pressEnter();
  expect(chat.declines()).toHaveLength(1);
  expect(chat.sends()).toHaveLength(0);

  await chat.answer({ ok: true });
  expect(chat.sends()).toHaveLength(1);
  expect(chat.sends()[0]).toMatchObject({ threadId: "t-bot", attachments: [expect.objectContaining({ id: ATTACHMENT_ID })] });
  // The upload went out with the message: the draft no longer stages it.
  expect(chat.staged()).toHaveLength(0);
  chat.client.close();
});

it("lets a removed chip's upload go once the host refused the waiting send, and sends nothing", async () => {
  const chat = openChatWithStagedPaste();
  await chat.pressEnter();
  expect(chat.declines()).toHaveLength(1);

  chat.leaveAndComeBack();
  chat.removeChip();
  expect(chat.staged()).toHaveLength(1);
  expect(readAttachmentUpload(UPLOAD_ID)).toMatchObject({ status: "ready" });

  await chat.answer({ ok: false, error: { code: "refused", reason: "closed", message: "The request is already closed.", retryable: false } });
  expect(chat.sends()).toHaveLength(0);
  // The send settled without it and its chip is gone: the upload is let go.
  expect(chat.staged()).toHaveLength(0);
  expect(readAttachmentUpload(UPLOAD_ID)).toBeUndefined();
  chat.client.close();
});
