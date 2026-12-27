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

  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
  close(): void {}
}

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

function makeLine(seq: number, at: string, event: Record<string, unknown>) {
  return { seq, at, ...event } as unknown as Extract<HostFrame, { type: "thread_event" }>["line"];
}

function pasteTextIntoEditor(textbox: HTMLElement, text: string): void {
  const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(pasteEvent, "clipboardData", {
    value: {
      getData: (type: string) => (type === "text/plain" ? text : ""),
      files: [],
      items: [],
      types: ["text/plain"],
    },
  });
  act(() => {
    textbox.dispatchEvent(
      new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
    );
    textbox.dispatchEvent(pasteEvent);
  });
}

let host: HTMLDivElement;
let root: Root;
let origMatchMedia: typeof window.matchMedia;
let origRAF: typeof globalThis.requestAnimationFrame;
let origCAF: typeof globalThis.cancelAnimationFrame;
let origRO: typeof globalThis.ResizeObserver;

beforeEach(() => {
  window.localStorage.clear();
  dismissContextMenu(false);
  resetConfirmDialogForTests();
  origMatchMedia = window.matchMedia;
  origRAF = globalThis.requestAnimationFrame;
  origCAF = globalThis.cancelAnimationFrame;
  origRO = globalThis.ResizeObserver;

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
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn();
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  dismissContextMenu(false);
  act(() => root.unmount());
  host.remove();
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

function createClient(): { transport: TestTransport; client: HostClient; cardsSubId: string } {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage() } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  const cardsSubId = cardsSub?.type === "subscribe_cards" ? cardsSub.subId : "";
  return { transport, client, cardsSubId };
}

function renderThreadWithApproval(threadId: string) {
  const { transport, client, cardsSubId } = createClient();
  const card = makeCard(threadId, { status: "needs_you", openAsks: 1 });
  act(() => {
    transport.emit({ type: "card_changed", subId: cardsSubId, card });
    transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"] });
  });
  renderWithHost(
    client,
    createElement(ThreadMode, {
      ui: {
        mode: "threads",
        threadId: card.id,
        botId: "main",
        panelThreadId: null,
        nativeAgent: null,
        sidebarOpen: false,
        threadsFoldOpen: false,
        snoozedShelfOpen: false,
        readPositions: {},
        firstSeenAnswers: {},
        hostReadState: false,
      } as unknown as UiState,
      setUi: vi.fn(),
      rail: null,
      lights: null,
      stamp: null,
      toggleSidebar: vi.fn(),
    } as unknown as React.ComponentProps<typeof ThreadMode>),
  );
  const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === card.id);
  const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
  act(() => {
    transport.emit({
      type: "thread_event",
      subId,
      threadId: card.id,
      line: makeLine(1, "2026-11-30T10:00:00.000Z", {
        type: "request.opened",
        requestId: "request-chat-1",
        runId: "run-1",
        // Item-less (as request.ask(approval) opens it), so the dock shows a live approval card.
        kind: "approval",
        summary: "Run the test suite?",
        context: "Only the requested tests will run.",
        openedAt: "2026-11-30T10:00:00.000Z",
        expiresAt: "2026-11-30T10:10:00.000Z",
      }),
    });
    transport.emit({ type: "thread_caught_up", subId, threadId: card.id, cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "thread_caught_up" }>["cursor"] });
  });
  return { transport, client };
}

async function typeApprovalWord(transport: TestTransport, text: string) {
  const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
  pasteTextIntoEditor(textbox, text);
  await act(async () => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
  // The binding hash comes from crypto.subtle, which settles on a later task, not a microtask.
  await act(async () => {
    await vi.waitFor(() => {
      expect(transport.sent.some((frame) => frame.type === "send_chat_approval")).toBe(true);
    }, { timeout: 5000 });
  });
}

describe("ThreadMode & BotChat followUpBehavior + thread confirmation runtime wiring", () => {
  it("wires followUpBehavior ('queue' vs 'steer'), Mod+Enter, Mod+Click, and preserves card 'collect' in ThreadMode", async () => {
    using _restore = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      followUpBehavior: "queue",
      sendShortcut: "enter",
    });

    const { transport, client, cardsSubId } = createClient();
    const runningCard = makeCard("t-run", { title: "Running thread", status: "running", followUpMode: "followup" });
    const collectCard = makeCard("t-collect", { title: "Collect thread", status: "running", followUpMode: "collect" });
    transport.emit({ type: "card_changed", subId: cardsSubId, card: runningCard });
    transport.emit({ type: "card_changed", subId: cardsSubId, card: collectCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", seq: 2 } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"] });

    const baseUi = {
      mode: "threads",
      threadId: "t-run",
      botId: "main",
      panelThreadId: null,
      nativeAgent: null,
      sidebarOpen: false,
      threadsFoldOpen: false,
      snoozedShelfOpen: false,
      readPositions: {},
      firstSeenAnswers: {},
      hostReadState: false,
    } as unknown as UiState;

    renderWithHost(
      client,
      createElement(ThreadMode, {
        ui: baseUi,
        setUi: vi.fn(),
        rail: null,
        lights: null,
        stamp: null,
        toggleSidebar: vi.fn(),
      } as unknown as React.ComponentProps<typeof ThreadMode>),
    );

    const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t-run");
    const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
    act(() => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-run",
        line: makeLine(1, "2026-11-30T10:00:00.000Z", {
          type: "run.started",
          runId: "run-1",
          inputIds: ["in-0"],
        }),
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: "t-run", cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "thread_caught_up" }>["cursor"] });
    });

    const getTextbox = () => host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')!;
    const sendInputs = () =>
      transport.sent.filter((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");

    // 1. followUpBehavior = "queue": Enter -> mode "followup"
    pasteTextIntoEditor(getTextbox(), "first queued");
    await act(async () => {
      getTextbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-run", text: "first queued", mode: "followup" });

    // 2. followUpBehavior = "queue": Ctrl+Enter -> opposite mode "steer"
    pasteTextIntoEditor(getTextbox(), "urgent steer");
    await act(async () => {
      getTextbox().dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }),
      );
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-run", text: "urgent steer", mode: "steer" });

    // 3. followUpBehavior = "steer": Enter -> mode "steer"; Ctrl+Click on [data-send] -> opposite mode "followup"
    await act(async () => {
      await updateClientSettings({ followUpBehavior: "steer" });
    });
    pasteTextIntoEditor(getTextbox(), "default steer");
    await act(async () => {
      getTextbox().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-run", text: "default steer", mode: "steer" });

    pasteTextIntoEditor(getTextbox(), "mod click queue");
    const sendBtn = host.querySelector<HTMLElement>("[data-send]")!;
    expect(sendBtn.getAttribute("aria-label")).toBe("Send (steers the running turn)");
    await act(async () => {
      sendBtn.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-run", text: "mod click queue", mode: "followup" });

    // 4. Switch to a card with followUpMode: "collect" -> ALWAYS preserves "collect" even under steer + Ctrl+Enter
    renderWithHost(
      client,
      createElement(ThreadMode, {
        ui: { ...baseUi, threadId: "t-collect" },
        setUi: vi.fn(),
        rail: null,
        lights: null,
        stamp: null,
        toggleSidebar: vi.fn(),
      } as unknown as React.ComponentProps<typeof ThreadMode>),
    );
    const collectSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t-collect");
    const collectSubId = collectSub?.type === "subscribe_thread" ? collectSub.subId : "";
    act(() => {
      transport.emit({
        type: "thread_event",
        subId: collectSubId,
        threadId: "t-collect",
        line: makeLine(1, "2026-11-30T10:00:00.000Z", {
          type: "run.started",
          runId: "run-c1",
          inputIds: ["in-c0"],
        }),
      });
      transport.emit({ type: "thread_caught_up", subId: collectSubId, threadId: "t-collect", cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "thread_caught_up" }>["cursor"] });
    });

    pasteTextIntoEditor(getTextbox(), "collect note");
    await act(async () => {
      getTextbox().dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }),
      );
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-collect", text: "collect note", mode: "collect" });
    client.close();
  });

  it("wires followUpBehavior, Mod+Enter, Mod+Click, and card 'collect' preservation in BotChat", async () => {
    using _restore = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      followUpBehavior: "queue",
      sendShortcut: "enter",
    });

    const { transport, client, cardsSubId } = createClient();
    const botCard = makeCard("t-bot", { kind: "bot", botId: "main", title: "GOAT", status: "running", followUpMode: "followup" });
    transport.emit({ type: "card_changed", subId: cardsSubId, card: botCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"] });

    renderWithHost(
      client,
      createElement(BotChat, {
        bot: {
          botId: "main",
          name: "GOAT",
          role: "chief",
          purpose: "",
          threadId: "t-bot",
          card: botCard,
          state: "working",
          needsYou: false,
          unread: false,
          children: { running: 0, waiting: 0, total: 0 },
          face: { color: "black", eyeStyle: "dot", mouthStyle: "smile" },
          defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
          updatedAt: "2026-11-30T10:00:00Z",
        },
        onOpenTask: vi.fn(),
      } as unknown as React.ComponentProps<typeof BotChat>),
    );

    const threadSub = transport.sent.find((f) => f.type === "subscribe_thread" && f.threadId === "t-bot");
    const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";
    act(() => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-bot",
        line: makeLine(1, "2026-11-30T10:00:00.000Z", {
          type: "run.started",
          runId: "run-b1",
          inputIds: ["in-b0"],
        }),
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: "t-bot", cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "thread_caught_up" }>["cursor"] });
    });

    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message GOAT"]')!;
    const sendInputs = () =>
      transport.sent.filter((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");

    // followUpBehavior = "queue": Enter -> "followup", Ctrl+Enter -> "steer"
    pasteTextIntoEditor(textbox, "bot queue");
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-bot", text: "bot queue", mode: "followup" });

    pasteTextIntoEditor(textbox, "bot steer");
    await act(async () => {
      textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-bot", text: "bot steer", mode: "steer" });

    // followUpBehavior = "steer": Ctrl+Click on [data-send] -> "followup"
    await act(async () => {
      await updateClientSettings({ followUpBehavior: "steer" });
    });
    pasteTextIntoEditor(textbox, "bot mod click");
    const sendBtn = host.querySelector<HTMLElement>("[data-send]")!;
    await act(async () => {
      sendBtn.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: true }));
      await Promise.resolve();
    });
    expect(sendInputs().at(-1)).toMatchObject({ threadId: "t-bot", text: "bot mod click", mode: "followup" });
    client.close();
  });

  it("wires confirmThreadUnpin, confirmThreadArchive, and confirmThreadDelete through themed confirmDialog in ThreadMode", async () => {
    using _restore = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      confirmThreadUnpin: true,
      confirmThreadArchive: true,
      confirmThreadDelete: true,
    });

    // Register a mock themed ConfirmDialogHost subscriber so requestConfirmDialog uses the in-app dialog (never window.confirm).
    const unsubHost = subscribeConfirmDialogHost(() => {});
    const windowConfirmSpy = vi.spyOn(window, "confirm").mockImplementation(() => {
      throw new Error("window.confirm must not be called when themed ConfirmDialogHost is mounted");
    });

    const { transport, client, cardsSubId } = createClient();
    const pinnedCard = makeCard("t-pin", {
      title: "Pinned release",
      pinnedAt: "2026-11-30T09:00:00Z",
      pinOrderKey: "a0",
    });
    transport.emit({ type: "card_changed", subId: cardsSubId, card: pinnedCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e1", seq: 1 } as unknown as Extract<HostFrame, { type: "cards_caught_up" }>["cursor"] });

    renderWithHost(
      client,
      createElement(ThreadMode, {
        ui: {
          mode: "threads",
          threadId: "t-pin",
          botId: "main",
          panelThreadId: null,
          nativeAgent: null,
          sidebarOpen: true,
          threadsFoldOpen: false,
          snoozedShelfOpen: false,
          readPositions: {},
          firstSeenAnswers: {},
          hostReadState: false,
        },
        setUi: vi.fn(),
        rail: null,
        lights: null,
        stamp: null,
        toggleSidebar: vi.fn(),
      } as unknown as React.ComponentProps<typeof ThreadMode>),
    );

    const openContextMenuItem = async (label: string) => {
      const row = host.querySelector<HTMLElement>('[data-sidebar-row*="t-pin"] [role="button"], [data-sidebar-row*="t-pin"]')!;
      expect(row).not.toBeNull();
      act(() => {
        row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
      });
      const menuBtn = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
        (btn) => btn.textContent?.trim() === label,
      );
      expect(menuBtn).toBeDefined();
      await act(async () => {
        menuBtn!.click();
        await Promise.resolve();
      });
    };

    // 1. Unpin with confirmThreadUnpin = true -> themed dialog; rapid double-click and click-while-closing
    // never queue a duplicate dialog; cancel aborts; confirm dispatches once; toggle false -> immediate unpin.
    const unpinBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Unpin thread"]');
    expect(unpinBtn).not.toBeNull();
    act(() => {
      unpinBtn!.click();
      unpinBtn!.click();
    });
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: 'Unpin thread "Pinned release"?\nThis will move the thread out of your pinned section.',
      variant: "default",
    });
    expect(transport.sent.some((f) => f.type === "unpin_thread")).toBe(false);
    await act(async () => {
      respondToConfirmDialog(false);
      // Clicking again while dialog is in "closing" state must also be ignored
      unpinBtn!.click();
      completeConfirmDialogClose();
      await Promise.resolve();
    });
    // No queued duplicate dialog after closing
    expect(readConfirmDialogState().status).toBe("idle");
    expect(transport.sent.some((f) => f.type === "unpin_thread")).toBe(false);

    // Double-click followed by confirming sends exactly one unpin_thread command
    act(() => {
      unpinBtn!.click();
      unpinBtn!.click();
    });
    await act(async () => {
      respondToConfirmDialog(true);
      completeConfirmDialogClose();
      await Promise.resolve();
    });
    expect(readConfirmDialogState().status).toBe("idle");
    expect(transport.sent.filter((f) => f.type === "unpin_thread" && f.threadId === "t-pin")).toHaveLength(1);

    await act(async () => {
      await updateClientSettings({ confirmThreadUnpin: false });
    });
    act(() => unpinBtn!.click());
    expect(transport.sent.filter((f) => f.type === "unpin_thread" && f.threadId === "t-pin")).toHaveLength(2);

    // 2. Archive with confirmThreadArchive = true -> themed dialog; confirm sends archive_thread; false -> immediate
    await openContextMenuItem("Archive thread");
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: 'Archive thread "Pinned release"?',
      variant: "default",
    });
    expect(transport.sent.some((f) => f.type === "archive_thread")).toBe(false);
    await act(async () => {
      respondToConfirmDialog(true);
      completeConfirmDialogClose();
      await Promise.resolve();
    });
    expect(transport.sent.filter((f) => f.type === "archive_thread" && f.threadId === "t-pin")).toHaveLength(1);

    await act(async () => {
      await updateClientSettings({ confirmThreadArchive: false });
    });
    await openContextMenuItem("Archive thread");
    expect(readConfirmDialogState().status).toBe("idle");
    expect(transport.sent.filter((f) => f.type === "archive_thread" && f.threadId === "t-pin")).toHaveLength(2);

    // 3. Delete with confirmThreadDelete = true -> destructive themed dialog; cancel aborts; false -> immediate
    await openContextMenuItem("Delete");
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      // This test host sends no host_status, so its soft delete setting is unknown: no recovery is promised.
      message: 'Delete thread "Pinned release"?\nIt may be deleted permanently: this host has not said whether it keeps deleted threads for 7 days.',
      variant: "destructive",
      labels: { confirm: "Delete" },
    });
    expect(transport.sent.some((f) => f.type === "delete_thread")).toBe(false);
    await act(async () => {
      respondToConfirmDialog(false);
      completeConfirmDialogClose();
      await Promise.resolve();
    });
    expect(transport.sent.some((f) => f.type === "delete_thread")).toBe(false);

    await act(async () => {
      await updateClientSettings({ confirmThreadDelete: false });
    });
    await openContextMenuItem("Delete");
    expect(readConfirmDialogState().status).toBe("idle");
    expect(transport.sent.some((f) => f.type === "delete_thread" && f.threadId === "t-pin")).toBe(true);
    expect(windowConfirmSpy).not.toHaveBeenCalled();

    unsubHost();
    client.close();
  });

  it("answers the one visible approval from chat and clears the composer only on success", async () => {
    const { transport, client } = renderThreadWithApproval("t-chat-approval-yes");
    await typeApprovalWord(transport, "Yes!");
    const command = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "send_chat_approval" }> =>
        frame.type === "send_chat_approval",
    );
    expect(command).toMatchObject({
      threadId: "t-chat-approval-yes",
      text: "Yes!",
      chatApprovalBinding: {
        requestId: "request-chat-1",
        cardRevision: Date.parse("2026-11-30T10:00:00.000Z"),
        expiresAtMs: Date.parse("2026-11-30T10:10:00.000Z"),
      },
    });
    expect(command?.chatApprovalBinding.approvalContentHash).toMatch(/^sha256:[0-9a-f]{64}$/);
    expect(transport.sent.some((frame) => frame.type === "send_input")).toBe(false);
    await act(async () => {
      if (command) transport.emit({ type: "command_result", reqId: command.reqId, ok: true, value: {} });
      await Promise.resolve();
    });
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')?.textContent).toBe("");
    client.close();
  });

  it("keeps the typed word and shows the host message when the approval card changed", async () => {
    const { transport, client } = renderThreadWithApproval("t-chat-approval-changed");
    await typeApprovalWord(transport, "yes");
    const command = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "send_chat_approval" }> =>
        frame.type === "send_chat_approval",
    );
    await act(async () => {
      if (command) {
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
      }
      await Promise.resolve();
    });
    expect(transport.sent.some((frame) => frame.type === "send_input")).toBe(false);
    await act(async () => {
      await vi.waitFor(() => {
        expect(host.textContent).toContain("Approval card changed; tap the card to review.");
      }, { timeout: 5000 });
    });
    expect(host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message"]')?.textContent).toBe("yes");
    client.close();
  });

  // A "yes" stays in the box then (requests/approvalFullText.test.tsx).
  it("falls back to the unchanged normal send path on invalid_params, for a word that declines", async () => {
    const { transport, client } = renderThreadWithApproval("t-chat-approval-fallback");
    await typeApprovalWord(transport, "no");
    const command = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "send_chat_approval" }> =>
        frame.type === "send_chat_approval",
    );
    await act(async () => {
      if (command) {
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
      }
      await Promise.resolve();
      await Promise.resolve();
    });
    const resolve = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "resolve_request" }> =>
        frame.type === "resolve_request",
    );
    await act(async () => {
      if (resolve) transport.emit({ type: "command_result", reqId: resolve.reqId, ok: true, value: {} });
      await Promise.resolve();
    });
    await act(async () => {
      await vi.waitFor(() => {
        const pendingResolve = transport.sent.find(
          (frame): frame is Extract<ClientFrame, { type: "resolve_request" }> =>
            frame.type === "resolve_request",
        );
        if (pendingResolve && pendingResolve !== resolve) {
          transport.emit({ type: "command_result", reqId: pendingResolve.reqId, ok: true, value: {} });
        }
        expect(transport.sent.some((frame) => frame.type === "send_input")).toBe(true);
      }, { timeout: 5000 });
    });
    expect(transport.sent.find((frame) => frame.type === "send_input")).toMatchObject({
      type: "send_input",
      threadId: "t-chat-approval-fallback",
      text: "no",
    });
    client.close();
  });
});
