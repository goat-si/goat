// @vitest-environment jsdom
// End-to-end picker-to-wire proof for remote @thread mentions:
// drives the real ThreadColumn + ComposerPromptEditor + useComposerTriggers + ComposerTriggerMenu +
// useThreadComposerState + HostClient + Outbox pipeline and asserts the SENT wire frame carries `machine`.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { DEFAULT_HOST_SETTINGS } from "@goat2/client";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import { selectCodexModel } from "../test/testSelectModel.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;

beforeEach(() => {
  window.localStorage.clear();
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  if (typeof document.fonts === "undefined") {
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: {
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      },
    });
  }
  if (!Range.prototype.getClientRects) {
    Range.prototype.getClientRects = (() => ({
      length: 0,
      item: () => null,
      [Symbol.iterator]: function* () {},
    })) as unknown as Range["getClientRects"];
  }
  if (!Range.prototype.getBoundingClientRect) {
    Range.prototype.getBoundingClientRect = (() =>
      new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  }
  const textProto = Text.prototype as unknown as { getClientRects?: () => DOMRectList };
  if (!textProto.getClientRects) {
    textProto.getClientRects = (() => ({
      length: 0,
      item: () => null,
      [Symbol.iterator]: function* () {},
    })) as unknown as () => DOMRectList;
  }
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
});

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  onSend: ((frame: ClientFrame) => void) | null = null;
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
    this.onSend?.(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.stateCbs) cb(next);
  }
  close() {}
}

function emitHostStatus(
  transport: TestTransport,
  opts: { readonly remoteThreadContext?: boolean } = {},
) {
  const statusSubs = transport.sent.filter(
    (f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> =>
      f.type === "subscribe_host_status",
  );
  const sub = statusSubs.at(-1);
  if (!sub) throw new Error("Expected subscribe_host_status frame");
  transport.emit({
    type: "host_status",
    subId: sub.subId,
    pressure: {
      level: "ok",
      since: "2026-12-03T00:00:00Z",
      reasons: [],
      loadPerCore: null,
      eventLoopDelayMs: null,
    },
    disk: {
      level: "ok",
      since: "2026-12-03T00:00:00Z",
      availableBytes: 0,
      totalBytes: 0,
    },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
    appearanceSync: true,
    ...(opts.remoteThreadContext ? { remoteThreadContext: true } : {}),
  } as HostFrame);
}

function makeCard(id: string, title: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function mountWithClient(
  client: HostClient,
  element: ReactNode,
): { host: HTMLDivElement; unmount: () => void } {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider
        value={{
          client,
          desktop: false,
          build: null,
          now: () => new Date("2026-12-01T00:01:00Z"),
        }}
      >
        <ProvidersProvider port={null}>{element}</ProvidersProvider>
      </HostProvider>,
    );
  });
  const unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  cleanup = unmount;
  return { host, unmount };
}

function appendTextToEditor(textbox: HTMLElement, text: string): void {
  const p = textbox.querySelector("p");
  if (!p) throw new Error("Composer paragraph missing");
  act(() => {
    textbox.focus();
    const sel = window.getSelection();
    const textNode = document.createTextNode(text);
    p.appendChild(textNode);
    const range = document.createRange();
    range.setStart(textNode, text.length);
    range.setEnd(textNode, text.length);
    sel?.removeAllRanges();
    sel?.addRange(range);
    textbox.dispatchEvent(
      new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }),
    );
  });
}

// Wait for the specific row to be committed, including when the picker needs a host search.
function waitForThreadOption(id: string) {
  return vi.waitFor(async () => {
    await act(async () => {});
    const row = document.querySelector<HTMLButtonElement>(`[data-composer-item-id="thread:${id}"]`);
    if (!row) throw new Error(`Mention picker is missing thread ${id}`);
    return row;
  });
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("remote @thread mention wire flow through ThreadColumn", () => {
  it("picks a real remote card row from @ picker, persists machine across draft reload, and emits send_input with machine", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const localCard = makeCard("thr-local-active-1", "Active Local Thread");
    const remoteMachine = { nodeId: "550e8400-e29b-41d4-a716-446655440000", name: "macbookair" };
    const remoteCard = makeCard("thr-shared-1", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });
    const localDecoy = makeCard("thr-shared-1", "Local Decoy Thread");

    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    expect(sub).toBeTruthy();

    act(() => {
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localCard });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: remoteCard });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localDecoy });
      transport.emit({
        type: "cards_caught_up",
        subId: sub!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
      emitHostStatus(transport, { remoteThreadContext: true });
    });

    const { host, unmount } = mountWithClient(
      client,
      createElement(ThreadColumn, { card: localCard, onStarted: () => {} }),
    );

    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    expect(textbox).not.toBeNull();
    appendTextToEditor(textbox!, "@Probe");

    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr-shared-1`);
    expect(remoteOption.textContent).toContain("Probe Air Code Word Recall");
    expect(remoteOption.textContent).toContain("macbookair");

    act(() => {
      remoteOption.click();
    });

    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    const chip = host.querySelector<HTMLElement>('[data-composer-chip="thread"]');
    expect(chip).not.toBeNull();
    expect(chip!.getAttribute("data-composer-thread-host")).toBe(remoteMachine.nodeId);
    expect(chip!.getAttribute("data-composer-thread-machine-name")).toBe("macbookair");

    // Unmount and remount to verify draft persistence & restore keeps machine.
    unmount();
    cleanup = null;
    const remounted = mountWithClient(
      client,
      createElement(ThreadColumn, { card: localCard, onStarted: () => {} }),
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    const restoredChip = remounted.host.querySelector<HTMLElement>('[data-composer-chip="thread"]');
    expect(restoredChip).not.toBeNull();
    expect(restoredChip!.getAttribute("data-composer-thread-host")).toBe(remoteMachine.nodeId);
    expect(restoredChip!.getAttribute("data-composer-thread-machine-name")).toBe("macbookair");

    const sendBtn = remounted.host.querySelector<HTMLButtonElement>("[data-send]");
    expect(sendBtn).not.toBeNull();
    await act(async () => {
      sendBtn!.click();
    });

    const sendFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sendFrame).toBeDefined();
    expect(sendFrame!.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-shared-1",
        title: "Probe Air Code Word Recall",
        machine: remoteMachine,
      },
    ]);
  });

  it("keeps same-id threads on local vs remote machines as two distinct chips and wire records (local without machine)", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const localCard = makeCard("thr-local-active-2", "Active Local Thread");
    const remoteMachine = { nodeId: "dev-air-99", name: "macbookair" };
    const remoteCard = makeCard("thr-same", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });
    const localDecoy = makeCard("thr-same", "Local Decoy Same Id");

    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    act(() => {
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localCard });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: remoteCard });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localDecoy });
      transport.emit({
        type: "cards_caught_up",
        subId: sub!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
      emitHostStatus(transport, { remoteThreadContext: true });
    });

    const { host } = mountWithClient(
      client,
      createElement(ThreadColumn, { card: localCard, onStarted: () => {} }),
    );
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    // 1. Pick local thread first
    appendTextToEditor(textbox, "@Decoy");
    const localOption = await waitForThreadOption("thr-same");
    act(() => {
      localOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    // 2. Pick remote thread with identical threadId
    appendTextToEditor(textbox, "@Probe");
    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr-same`);
    act(() => {
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    const chips = host.querySelectorAll<HTMLElement>('[data-composer-chip="thread"]');
    expect(chips).toHaveLength(2);
    expect(chips[0]?.hasAttribute("data-composer-thread-host")).toBe(false);
    expect(chips[1]?.getAttribute("data-composer-thread-host")).toBe("dev-air-99");

    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });

    const sendFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sendFrame?.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-same",
        title: "Local Decoy Same Id",
      },
      {
        kind: "thread",
        mentionId: "thread_2",
        threadId: "thr-same",
        title: "Probe Air Code Word Recall",
        machine: remoteMachine,
      },
    ]);
    expect("machine" in (sendFrame?.contextRecords?.[0] ?? {})).toBe(false);
  });

  it("picks a remote thread returned only via federated search_threads and emits machine on send_input", async () => {
    const transport = new TestTransport();
    transport.onSend = (frame) => {
      if (frame.type === "search_threads") {
        queueMicrotask(() => {
          transport.emit({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: {
              searchThreads: {
                matches: [
                  {
                    threadId: "thr-air-old",
                    title: "Probe Air Archived Recall",
                    status: "idle",
                    updatedAt: "2026-12-01T00:00:00Z",
                    archived: false,
                    source: "title",
                    snippet: "Probe Air Archived Recall",
                    host: "dev-air-search",
                    hostName: "macbookair",
                    kind: "user",
                    sideChat: false,
                  },
                ],
                hasMore: false,
                total: 1,
                nextOffset: 1,
                truncated: false,
                indexComplete: true,
              },
            },
          });
        });
      }
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const localCard = makeCard("thr-local-active-3", "Active Local Thread");
    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    act(() => {
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localCard });
      transport.emit({
        type: "cards_caught_up",
        subId: sub!.subId,
        cursor: { epoch: "e1", cardSeq: 1 },
      });
      emitHostStatus(transport, { remoteThreadContext: true });
    });

    const { host } = mountWithClient(
      client,
      createElement(ThreadColumn, { card: localCard, onStarted: () => {} }),
    );
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    appendTextToEditor(textbox, "@Probe");

    const remoteOption = await waitForThreadOption("dev-air-search:thr-air-old");
    act(() => {
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });

    const sendFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sendFrame?.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-air-old",
        title: "Probe Air Archived Recall",
        machine: { nodeId: "dev-air-search", name: "macbookair" },
      },
    ]);
  });

  it("reproduces L1 New-Thread Hero sequence: @probe air -> mouse-click remote card -> type question -> Enter emits start_thread with machine", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const port = hostProviderPort(client);
    const remoteMachine = { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" };
    const remoteCard = makeCard("thr_22d6ecb1", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });
    const localDecoy = makeCard("thr_local_decoy", "Local Decoy");

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <HostProvider
          value={{
            client,
            desktop: false,
            build: null,
            now: () => new Date("2026-12-01T00:01:00Z"),
          }}
        >
          <ProvidersProvider port={port}>
            <ThreadColumn card={null} onStarted={() => {}} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => {
        port.dispose();
        root.unmount();
      });
      host.remove();
      client.close();
    };

    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    const providersSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_providers" }> =>
        f.type === "subscribe_providers",
    );
    expect(cardsSub).toBeTruthy();
    expect(providersSub).toBeTruthy();

    act(() => {
      transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: remoteCard });
      transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: localDecoy });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSub!.subId,
        cursor: { epoch: "e1", cardSeq: 2 },
      });
      transport.emit({
        type: "providers",
        subId: providersSub!.subId,
        providers: demoProviderEntries("2026-12-03T00:00:00Z"),
      });
    });

    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    expect(host.querySelector("[data-new-thread]")).not.toBeNull();
    selectCodexModel(host);

    // 1. Type "@probe air"
    appendTextToEditor(textbox, "@probe air");
    // 2. Mouse-click the macbookair row (pointerdown -> mousedown -> click)
    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr_22d6ecb1`);
    expect(remoteOption.textContent).toContain("Probe Air Code Word Recall");
    expect(remoteOption.textContent).toContain("macbookair");
    act(() => {
      remoteOption.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
      remoteOption.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    // 3. Type follow-up question AFTER the chip
    appendTextToEditor(textbox, "What is the code word?");
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    // Until a settings frame arrives, neither Send nor Enter may start this draft locally.
    const key = "goat2:last-execution-machine:v1";
    localStorage.setItem(key, "prior");
    const enter = () => textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await act(async () => { enter(); });
    expect(transport.sent.some(f => f.type === "start_thread")).toBe(false);
    expect(host.textContent).toContain("Finding your default machine");
    const settings = transport.sent.find(f => f.type === "subscribe_settings")!;
    const fleet = transport.sent.find(f => f.type === "subscribe_fleet")!;
    act(() => {
      transport.emit({ type: "fleet", subId: fleet.subId, snapshot: { machines: [] } });
      transport.emit({ type: "settings", subId: settings.subId, settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: "gone" } });
    });
    await act(async () => { enter(); });
    expect(transport.sent.some(f => f.type === "start_thread")).toBe(false);
    expect(host.textContent).toContain("gone is no longer in your fleet.");
    act(() => Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Use this machine")!.click());

    // 4. Press Enter to submit from the New-Thread Hero
    await act(async () => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
      );
      await new Promise((r) => setTimeout(r, 20));
    });

    const startFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "start_thread" }> => f.type === "start_thread",
    );
    expect(startFrame).toBeDefined();
    expect(startFrame!.text).toContain(
      `[Thread: Probe Air Code Word Recall](thread:${remoteMachine.nodeId}:thr_22d6ecb1)`,
    );
    expect(startFrame!.text).toContain("What is the code word?");
    expect(startFrame!.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr_22d6ecb1",
        title: "Probe Air Code Word Recall",
        machine: remoteMachine,
      },
    ]);
    expect(localStorage.getItem(key)).toBe("prior");
    await act(async () => transport.emit({ type: "command_result", reqId: startFrame!.reqId, ok: true, value: { threadId: "sent" } }));
    expect(localStorage.getItem(key)).toBeNull();
  });

  it("forwards local and remote @thread contextRecords on /side commands from ThreadColumn", async () => {
    const remoteMachine = { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" };
    const localActive = makeCard("thr-local-side-parent", "Active Main Thread");
    const localMention = makeCard("thr-local-ref", "Local Architecture Notes");
    const remoteMention = makeCard("thr-air-ref", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });
    const receivedSideCommands: Array<{ prompt: string; contextRecords: unknown }> = [];

    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    act(() => {
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localActive });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localMention });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: remoteMention });
      transport.emit({
        type: "cards_caught_up",
        subId: sub!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
      emitHostStatus(transport, { remoteThreadContext: true });
    });

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const port = hostProviderPort(client);
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date("2026-12-03T00:00:00Z"), desktop: false, build: null }}>
          <ProvidersProvider port={port}>
            <ThreadColumn
              card={localActive}
              onStarted={() => {}}
              onSideCommand={(prompt, contextRecords) => {
                receivedSideCommands.push({ prompt, contextRecords });
                return true;
              }}
            />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => {
        port.dispose();
        root.unmount();
      });
      host.remove();
      client.close();
    };

    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    appendTextToEditor(textbox, "/side @Local Architecture");
    const localOption = await waitForThreadOption("thr-local-ref");
    act(() => {
      localOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    appendTextToEditor(textbox, "@Probe Air");
    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr-air-ref`);
    act(() => {
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    appendTextToEditor(textbox, "compare these");
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });

    expect(receivedSideCommands).toHaveLength(1);
    expect(receivedSideCommands[0]?.prompt).toContain("compare these");
    expect(receivedSideCommands[0]?.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-local-ref",
        title: "Local Architecture Notes",
      },
      {
        kind: "thread",
        mentionId: "thread_2",
        threadId: "thr-air-ref",
        title: "Probe Air Code Word Recall",
        machine: remoteMachine,
      },
    ]);
  });

  it("blocks remote @thread mentions with a visible notice when host_status omits remoteThreadContext, while still allowing local mentions", async () => {
    const remoteMachine = { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" };
    const localActive = makeCard("thr-local-old-host", "Active Local Thread");
    const remoteCard = makeCard("thr-air-old-host", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });
    const localRef = makeCard("thr-local-ref-old", "Local Allowed Thread");

    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    );
    act(() => {
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localActive });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: remoteCard });
      transport.emit({ type: "card_changed", subId: sub!.subId, card: localRef });
      transport.emit({
        type: "cards_caught_up",
        subId: sub!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
    });

    const { host } = mountWithClient(
      client,
      <ThreadColumn card={localActive} onStarted={() => {}} />,
    );

    // Emit a legacy host_status lacking remoteThreadContext.
    act(() => {
      emitHostStatus(transport, { remoteThreadContext: false });
    });

    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    // 1. Local @thread mention is still allowed when host_status omits remoteThreadContext.
    appendTextToEditor(textbox, "@Local Allowed");
    const localOption = await waitForThreadOption("thr-local-ref-old");
    act(() => {
      localOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(1);

    // 2. Remote @thread mention is refused with a visible notice instead of silently stripping machine.
    appendTextToEditor(textbox, "@Probe Air");
    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr-air-old-host`);
    act(() => {
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    // Attempt to send -> must NOT send send_input to an older host that would silently strip machine.
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
    expect(host.textContent).toContain(
      "This GOAT host does not support mentioning threads on another machine (macbookair).",
    );
    // Draft stays intact so the user does not lose their text.
    expect(host.querySelectorAll('[data-composer-chip="thread"]')).toHaveLength(1);

    // 3. Once host advertises remoteThreadContext: true, sending succeeds with machine intact.
    act(() => {
      emitHostStatus(transport, { remoteThreadContext: true });
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-send]")!.click();
    });
    const sent = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sent).toHaveLength(2);
    expect(sent[1]?.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "thr-air-old-host",
        title: "Probe Air Code Word Recall",
        machine: remoteMachine,
      },
    ]);
    // Stale unsupported-host notice clears once the retry succeeds.
    expect(host.textContent).not.toContain(
      "This GOAT host does not support mentioning threads on another machine",
    );
  });

  it("holds queued remote mentions on reconnect until host_status arrives (even when cards_caught_up arrives first) and blocks Send to main thread on a legacy host", async () => {
    const remoteMachine = { nodeId: "348ed2bc-1234-4567-89ab-0123456789ab", name: "macbookair" };
    const mainCard = makeCard("thr-main-legacy", "Main Thread");
    const sideCard = makeCard("thr-side-legacy", "Side 1", { sideChatOf: "thr-main-legacy" });
    const remoteCard = makeCard("thr-air-legacy-2", "Probe Air Code Word Recall", {
      machine: remoteMachine,
    });

    // 1. Start disconnected, queue a remote @thread message, then reconnect and deliver cards_caught_up BEFORE host_status.
    const transport = new TestTransport();
    transport.state = "closed";
    const client1 = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    client1.sendMessage(
      { threadId: mainCard.id },
      "[Thread: Probe Air Code Word Recall](thread:348ed2bc-1234-4567-89ab-0123456789ab:thr-air-legacy-2) check",
      "followup",
      undefined,
      [
        {
          kind: "thread",
          mentionId: "thread_1",
          threadId: remoteCard.id,
          title: remoteCard.title,
          machine: remoteMachine,
        },
      ],
    );
    expect(client1.getSnapshot().outbox).toHaveLength(1);
    expect(client1.getSnapshot().outbox[0]?.status).toBe("queued");

    // Reopen connection and deliver cards_caught_up FIRST (before host_status arrives).
    act(() => {
      transport.setState("open");
    });
    const cardsSub1 = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards")
      .at(-1);
    expect(cardsSub1).toBeDefined();
    act(() => {
      transport.emit({ type: "card_changed", subId: cardsSub1!.subId, card: mainCard });
      transport.emit({ type: "card_changed", subId: cardsSub1!.subId, card: sideCard });
      transport.emit({ type: "card_changed", subId: cardsSub1!.subId, card: remoteCard });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSub1!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
    });

    // Must hold queued (ZERO send_input emitted) while current connection's host_status is still unknown.
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    expect(client1.getSnapshot().outbox[0]?.status).toBe("queued");

    // Legacy host_status arrives WITHOUT remoteThreadContext -> refuses entry without ever emitting send_input.
    act(() => {
      emitHostStatus(transport, { remoteThreadContext: false });
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    expect(client1.getSnapshot().outbox[0]?.status).toBe("failed");
    expect(client1.getSnapshot().outbox[0]?.error).toContain("macbookair");

    // 2. Send to main thread inside side-chat ThreadColumn also respects legacy host_status and keeps side draft.
    const { host } = mountWithClient(
      client1,
      <>
        <ThreadColumn card={mainCard} onStarted={() => {}} />
        <ThreadColumn card={sideCard} sideChatOf={mainCard} onStarted={() => {}} />
      </>,
    );
    const editors = host.querySelectorAll<HTMLElement>('[data-testid="composer-editor"]');
    expect(editors).toHaveLength(2);
    const sideEditor = editors[1]!;
    appendTextToEditor(sideEditor, "@Probe Air");
    const remoteOption = await waitForThreadOption(`${remoteMachine.nodeId}:thr-air-legacy-2`);
    act(() => {
      remoteOption.click();
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });

    const sendToMainBtn = host.querySelector<HTMLButtonElement>("[data-send-to-main]");
    expect(sendToMainBtn).not.toBeNull();
    await act(async () => {
      sendToMainBtn!.click();
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    expect(host.textContent).toContain(
      "This GOAT host does not support mentioning threads on another machine (macbookair).",
    );
    // Side chat draft remains intact so nothing is lost.
    expect(sideEditor.querySelectorAll('[data-composer-chip="thread"]')).toHaveLength(1);

    // 3. Reconnect to a capable host (cards_caught_up first, then host_status with remoteThreadContext: true) flushes cleanly.
    const entryId = client1.getSnapshot().outbox[0]!.clientRequestId;
    act(() => {
      transport.setState("closed");
      client1.resend(entryId);
      transport.setState("open");
    });
    const cardsSub2 = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards")
      .at(-1);
    act(() => {
      transport.emit({ type: "card_changed", subId: cardsSub2!.subId, card: mainCard });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSub2!.subId,
        cursor: { epoch: "e1", cardSeq: 3 },
      });
    });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    act(() => {
      emitHostStatus(transport, { remoteThreadContext: true });
    });
    const flushed = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(flushed).toHaveLength(1);
    expect(flushed[0]?.contextRecords?.[0]).toMatchObject({
      kind: "thread",
      threadId: remoteCard.id,
      machine: remoteMachine,
    });
    client1.close();
  });
});
