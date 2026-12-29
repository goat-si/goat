// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { ProvidersProvider } from "./providers/context.tsx";
import { BotChat } from "./app/BotChat.tsx";
import { ThreadMode } from "./threads/ThreadMode.tsx";
import type { UiState } from "./ui-state/uiState.ts";
import { dismissContextMenu } from "./contextMenuFallback.ts";
import { __setClientSettingsForTests, updateClientSettings } from "./hooks/useSettings.ts";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "./confirmDialog.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame): void { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void): () => void { this.frameCbs.add(cb); return () => this.frameCbs.delete(cb); }
  onState(cb: (s: ConnectionState) => void): () => void { this.stateCbs.add(cb); return () => this.stateCbs.delete(cb); }
  emit(frame: HostFrame): void { for (const cb of this.frameCbs) cb(frame); }
  close(): void {}
}

type FrameOf<T extends ClientFrame["type"]> = Extract<ClientFrame, { type: T }>;
const sentOf = <T extends ClientFrame["type"]>(transport: TestTransport, type: T): FrameOf<T>[] =>
  transport.sent.filter((f): f is FrameOf<T> => f.type === type);

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title: "Test thread",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt: "2026-11-30T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function makeUi(patch: Partial<UiState> = {}): UiState {
  return {
    mode: "threads",
    threadId: null,
    botId: "main",
    panelThreadId: null,
    nativeAgent: null,
    sidebarOpen: false,
    threadsFoldOpen: false,
    snoozedShelfOpen: false,
    readPositions: {},
    firstSeenAnswers: {},
    hostReadState: false,
    ...patch,
  } as unknown as UiState;
}

function pasteTextIntoEditor(textbox: HTMLElement, text: string): void {
  const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(pasteEvent, "clipboardData", {
    value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
  });
  act(() => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    textbox.dispatchEvent(pasteEvent);
  });
}

async function sendViaEnter(textbox: HTMLElement, text: string, init: KeyboardEventInit = {}): Promise<void> {
  pasteTextIntoEditor(textbox, text);
  await act(async () => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init }));
    await Promise.resolve();
  });
}

let host: HTMLDivElement;
let root: Root;
let origMatchMedia: typeof window.matchMedia;
let origRAF: typeof globalThis.requestAnimationFrame;
let origCAF: typeof globalThis.cancelAnimationFrame;
let origRO: typeof globalThis.ResizeObserver;
const openClients: HostClient[] = [];

beforeEach(() => {
  window.localStorage.clear();
  dismissContextMenu(false);
  resetConfirmDialogForTests();
  origMatchMedia = window.matchMedia;
  origRAF = globalThis.requestAnimationFrame;
  origCAF = globalThis.cancelAnimationFrame;
  origRO = globalThis.ResizeObserver;

  window.matchMedia = vi.fn().mockImplementation((q: string) => ({
    matches: false, media: q, onchange: null,
    addListener: vi.fn(), removeListener: vi.fn(),
    addEventListener: vi.fn(), removeEventListener: vi.fn(), dispatchEvent: vi.fn(),
  }));
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn();
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  dismissContextMenu(false);
  act(() => root.unmount());
  host.remove();
  while (openClients.length) openClients.pop()?.close();
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  resetConfirmDialogForTests();
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  vi.restoreAllMocks();
});

function renderWithHost(client: HostClient, node: ReactNode): void {
  act(() => {
    root.render(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date("2026-11-30T10:05:00Z"), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(ProvidersProvider, { port: null } as unknown as React.ComponentProps<typeof ProvidersProvider>, node),
      ),
    );
  });
}

function renderThreadMode(client: HostClient, uiPatch: Partial<UiState>): void {
  renderWithHost(
    client,
    createElement(ThreadMode, {
      ui: makeUi(uiPatch),
      setUi: vi.fn(),
      rail: null,
      lights: null,
      stamp: null,
      toggleSidebar: vi.fn(),
    } as unknown as React.ComponentProps<typeof ThreadMode>),
  );
}

function createClient(cards: ThreadCard[] = []): { transport: TestTransport; client: HostClient } {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage() } as unknown as ConstructorParameters<typeof HostClient>[1]);
  openClients.push(client);
  const cardsSubId = sentOf(transport, "subscribe_cards")[0]?.subId ?? "";
  if (cards.length > 0) {
    act(() => {
      for (const card of cards) transport.emit({ type: "card_changed", subId: cardsSubId, card });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSubId,
        cursor: { epoch: "e1", seq: cards.length } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"],
      });
    });
  }
  return { transport, client };
}

function seedThreadEvents(transport: TestTransport, threadId: string, events: Array<Record<string, unknown>>): void {
  const subId = sentOf(transport, "subscribe_thread").find((f) => f.threadId === threadId)?.subId ?? "";
  act(() => {
    events.forEach((event, idx) => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId,
        line: { seq: idx + 1, at: "2026-11-30T10:00:00.000Z", ...event } as unknown as Extract<HostFrame, { type: "thread_event" }>["line"],
      });
    });
    transport.emit({
      type: "thread_caught_up",
      subId,
      threadId,
      cursor: { epoch: "e1", seq: events.length } as unknown as Extract<HostFrame, { type: "thread_caught_up" }>["cursor"],
    });
  });
}

function renderThreadWithApproval(threadId: string) {
  const card = makeCard(threadId, { status: "needs_you", openAsks: 1 });
  const { transport, client } = createClient([card]);
  renderThreadMode(client, { threadId: card.id });
  seedThreadEvents(transport, card.id, [{
    type: "request.opened",
    requestId: "request-chat-1",
    runId: "run-1",
    // Item-less (as request.ask(approval) opens it), so the dock shows a live approval card.
    kind: "approval",
    summary: "Run the test suite?",
    context: "Only the requested tests will run.",
    openedAt: "2026-11-30T10:00:00.000Z",
    expiresAt: "2026-11-30T10:10:00.000Z",
  }]);
  return { transport, client };
}

async function typeApprovalWord(transport: TestTransport, text: string) {
  const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
  await sendViaEnter(textbox, text);
  // The binding hash comes from crypto.subtle, which settles on a later task, not a microtask.
  await act(async () => {
    await vi.waitFor(() => {
      expect(sentOf(transport, "send_chat_approval").length).toBeGreaterThan(0);
    }, { timeout: 5000 });
  });
  return sentOf(transport, "send_chat_approval").at(-1)!;
}

describe("ThreadMode & BotChat followUpBehavior + thread confirmation runtime wiring", () => {
  it("wires followUpBehavior ('queue' vs 'steer'), Mod+Enter, Mod+Click, and preserves card 'collect' in ThreadMode", async () => {
    using _restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, followUpBehavior: "queue", sendShortcut: "enter" });
    const { transport, client } = createClient([
      makeCard("t-run", { title: "Running thread", status: "running", followUpMode: "followup" }),
      makeCard("t-collect", { title: "Collect thread", status: "running", followUpMode: "collect" }),
    ]);

    renderThreadMode(client, { threadId: "t-run" });
    seedThreadEvents(transport, "t-run", [{ type: "run.started", runId: "run-1", inputIds: ["in-0"] }]);

    const getTextbox = () => host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;

    // 1. followUpBehavior = "queue": Enter -> "followup"; Ctrl+Enter -> opposite "steer"
    await sendViaEnter(getTextbox(), "first queued");
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-run", text: "first queued", mode: "followup" });

    await sendViaEnter(getTextbox(), "urgent steer", { ctrlKey: true });
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-run", text: "urgent steer", mode: "steer" });

    // 2. followUpBehavior = "steer": Enter -> "steer"; Ctrl+Click on [data-send] -> opposite "followup"
    await act(async () => { await updateClientSettings({ followUpBehavior: "steer" }); });
    await sendViaEnter(getTextbox(), "default steer");
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-run", text: "default steer", mode: "steer" });

    pasteTextIntoEditor(getTextbox(), "mod click queue");
    const sendBtn = host.querySelector<HTMLElement>("[data-send]")!;
    expect(sendBtn.getAttribute("aria-label")).toBe("Send (steers the running turn)");
    await act(async () => {
      sendBtn.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true }));
      await Promise.resolve();
    });
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-run", text: "mod click queue", mode: "followup" });

    // 3. Card with followUpMode: "collect" ALWAYS preserves "collect" even under steer + Ctrl+Enter
    renderThreadMode(client, { threadId: "t-collect" });
    seedThreadEvents(transport, "t-collect", [{ type: "run.started", runId: "run-c1", inputIds: ["in-c0"] }]);
    await sendViaEnter(getTextbox(), "collect note", { ctrlKey: true });
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-collect", text: "collect note", mode: "collect" });
  });

  it("wires followUpBehavior, Mod+Enter, Mod+Click, and card 'collect' preservation in BotChat", async () => {
    using _restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, followUpBehavior: "queue", sendShortcut: "enter" });
    const botCard = makeCard("t-bot", { kind: "bot", botId: "main", title: "GOAT", status: "running", followUpMode: "followup" });
    const { transport, client } = createClient([botCard]);

    renderWithHost(
      client,
      createElement(BotChat, {
        bot: {
          botId: "main", name: "GOAT", role: "chief", purpose: "", threadId: "t-bot", card: botCard,
          state: "working", needsYou: false, unread: false, children: { running: 0, waiting: 0, total: 0 },
          face: { color: "black", eyeStyle: "dot", mouthStyle: "smile" },
          defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
          updatedAt: "2026-11-30T10:00:00Z",
        },
        onOpenTask: vi.fn(),
      } as unknown as React.ComponentProps<typeof BotChat>),
    );
    seedThreadEvents(transport, "t-bot", [{ type: "run.started", runId: "run-b1", inputIds: ["in-b0"] }]);

    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message GOAT"]')!;

    await sendViaEnter(textbox, "bot queue");
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-bot", text: "bot queue", mode: "followup" });

    await sendViaEnter(textbox, "bot steer", { ctrlKey: true });
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-bot", text: "bot steer", mode: "steer" });

    await act(async () => { await updateClientSettings({ followUpBehavior: "steer" }); });
    pasteTextIntoEditor(textbox, "bot mod click");
    await act(async () => {
      host.querySelector<HTMLElement>("[data-send]")!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true }));
      await Promise.resolve();
    });
    expect(sentOf(transport, "send_input").at(-1)).toMatchObject({ threadId: "t-bot", text: "bot mod click", mode: "followup" });
  });

  it("wires confirmThreadUnpin, confirmThreadArchive, and confirmThreadDelete through themed confirmDialog in ThreadMode", async () => {
    using _restore = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      confirmThreadUnpin: true,
      confirmThreadArchive: true,
      confirmThreadDelete: true,
    });

    const unsubHost = subscribeConfirmDialogHost(() => {});
    const windowConfirmSpy = vi.spyOn(window, "confirm").mockImplementation(() => {
      throw new Error("window.confirm must not be called when themed ConfirmDialogHost is mounted");
    });

    const { transport, client } = createClient([
      makeCard("t-pin", { title: "Pinned release", pinnedAt: "2026-11-30T09:00:00Z", pinOrderKey: "a0" }),
    ]);
    renderThreadMode(client, { threadId: "t-pin", sidebarOpen: true });

    const openContextMenuItem = async (label: string) => {
      const row = host.querySelector<HTMLElement>('[data-sidebar-row*="t-pin"] [role="button"], [data-sidebar-row*="t-pin"]')!;
      expect(row).not.toBeNull();
      act(() => row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 40 })));
      const menuBtn = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
        (btn) => btn.textContent?.trim() === label,
      );
      expect(menuBtn).toBeDefined();
      await act(async () => { menuBtn!.click(); await Promise.resolve(); });
    };

    const respondAndClose = async (confirmed: boolean, whileClosing?: () => void) => {
      await act(async () => {
        respondToConfirmDialog(confirmed);
        whileClosing?.();
        completeConfirmDialogClose();
        await Promise.resolve();
      });
    };

    // 1. Unpin: rapid double-click and click-while-closing never queue a duplicate dialog; cancel aborts; confirm sends once.
    const unpinBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Unpin thread"]')!;
    expect(unpinBtn).not.toBeNull();
    act(() => { unpinBtn.click(); unpinBtn.click(); });
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: 'Unpin thread "Pinned release"?\nThis will move the thread out of your pinned section.',
      variant: "default",
    });
    expect(sentOf(transport, "unpin_thread")).toHaveLength(0);

    await respondAndClose(false, () => unpinBtn.click());
    expect(readConfirmDialogState().status).toBe("idle");
    expect(sentOf(transport, "unpin_thread")).toHaveLength(0);

    act(() => { unpinBtn.click(); unpinBtn.click(); });
    await respondAndClose(true);
    expect(readConfirmDialogState().status).toBe("idle");
    expect(sentOf(transport, "unpin_thread").filter((f) => f.threadId === "t-pin")).toHaveLength(1);

    await act(async () => { await updateClientSettings({ confirmThreadUnpin: false }); });
    act(() => unpinBtn.click());
    expect(sentOf(transport, "unpin_thread").filter((f) => f.threadId === "t-pin")).toHaveLength(2);

    // 2. Archive: themed dialog confirms once; false setting dispatches immediately.
    await openContextMenuItem("Archive thread");
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: 'Archive thread "Pinned release"?',
      variant: "default",
    });
    expect(sentOf(transport, "archive_thread")).toHaveLength(0);
    await respondAndClose(true);
    expect(sentOf(transport, "archive_thread").filter((f) => f.threadId === "t-pin")).toHaveLength(1);

    await act(async () => { await updateClientSettings({ confirmThreadArchive: false }); });
    await openContextMenuItem("Archive thread");
    expect(readConfirmDialogState().status).toBe("idle");
    expect(sentOf(transport, "archive_thread").filter((f) => f.threadId === "t-pin")).toHaveLength(2);

    // 3. Delete: destructive themed dialog; cancel aborts; false setting dispatches immediately.
    await openContextMenuItem("Delete");
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: 'Delete thread "Pinned release"?\nIt may be deleted permanently: this host has not said whether it keeps deleted threads for 7 days.',
      variant: "destructive",
      labels: { confirm: "Delete" },
    });
    expect(sentOf(transport, "delete_thread")).toHaveLength(0);
    await respondAndClose(false);
    expect(sentOf(transport, "delete_thread")).toHaveLength(0);

    await act(async () => { await updateClientSettings({ confirmThreadDelete: false }); });
    await openContextMenuItem("Delete");
    expect(readConfirmDialogState().status).toBe("idle");
    expect(sentOf(transport, "delete_thread").some((f) => f.threadId === "t-pin")).toBe(true);
    expect(windowConfirmSpy).not.toHaveBeenCalled();

    unsubHost();
  });

  it("answers the one visible approval from chat and clears the composer only on success", async () => {
    const { transport } = renderThreadWithApproval("t-chat-approval-yes");
    const command = await typeApprovalWord(transport, "Yes!");
    expect(command).toMatchObject({
      threadId: "t-chat-approval-yes",
      text: "Yes!",
      chatApprovalBinding: {
        requestId: "request-chat-1",
        cardRevision: Date.parse("2026-11-30T10:00:00.000Z"),
        expiresAtMs: Date.parse("2026-11-30T10:10:00.000Z"),
      },
    });
    expect(command.chatApprovalBinding.approvalContentHash).toMatch(/^sha256:[0-9a-f]{64}$/);
    expect(sentOf(transport, "send_input")).toHaveLength(0);
    await act(async () => {
      transport.emit({ type: "command_result", reqId: command.reqId, ok: true, value: {} });
      await Promise.resolve();
    });
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')?.textContent).toBe("");
  });

  it("keeps the typed word and shows the host message when the approval card changed", async () => {
    const { transport } = renderThreadWithApproval("t-chat-approval-changed");
    const command = await typeApprovalWord(transport, "yes");
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: command.reqId,
        ok: false,
        error: {
          code: "permission_denied",
          reason: "not_allowed",
          message: "Approval card changed; tap the card to review.",
          retryable: false,
        },
      });
      await Promise.resolve();
    });
    expect(sentOf(transport, "send_input")).toHaveLength(0);
    await act(async () => {
      await vi.waitFor(() => {
        expect(host.textContent).toContain("Approval card changed; tap the card to review.");
      }, { timeout: 5000 });
    });
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')?.textContent).toBe("yes");
  });

  // A "yes" stays in the box then (requests/approvalFullText.test.tsx).
  it("falls back to the unchanged normal send path on invalid_params, for a word that declines", async () => {
    const { transport } = renderThreadWithApproval("t-chat-approval-fallback");
    const command = await typeApprovalWord(transport, "no");
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: command.reqId,
        ok: false,
        error: {
          code: "invalid_request",
          reason: "invalid_params",
          message: "This host does not support chat approvals.",
          retryable: false,
        },
      });
      await Promise.resolve();
      await Promise.resolve();
    });
    const resolve = sentOf(transport, "resolve_request")[0];
    await act(async () => {
      if (resolve) transport.emit({ type: "command_result", reqId: resolve.reqId, ok: true, value: {} });
      await Promise.resolve();
    });
    await act(async () => {
      await vi.waitFor(() => {
        const pendingResolve = sentOf(transport, "resolve_request")[0];
        if (pendingResolve && pendingResolve !== resolve) {
          transport.emit({ type: "command_result", reqId: pendingResolve.reqId, ok: true, value: {} });
        }
        expect(sentOf(transport, "send_input").length).toBeGreaterThan(0);
      }, { timeout: 5000 });
    });
    expect(sentOf(transport, "send_input")[0]).toMatchObject({
      type: "send_input",
      threadId: "t-chat-approval-fallback",
      text: "no",
    });
  });
});
