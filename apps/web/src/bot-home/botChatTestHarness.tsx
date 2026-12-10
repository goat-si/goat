// Shared jsdom harness for BotChat tests: a scriptable transport, a bot card, and a mount helper inside HostProvider.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { vi } from "vitest";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { BotRowData } from "../host/store.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";

export class BotChatTestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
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

export function makeBotCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "bot",
    title: "GOAT",
    projectId: null,
    botId: "main",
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
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-11-30T00:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

export function botRow(card: ThreadCard): BotRowData {
  return { botId: "main", name: "GOAT", purpose: "", role: "main", face: { shape: "squircle", color: "goat", goat: true }, threadId: card.id, card, state: "idle", line: "", updatedAt: card.updatedAt };
}

/** A connected client whose cards feed already holds `card`. */
export function connectedClient(card: ThreadCard) {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (cardsSub?.type === "subscribe_cards") {
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
  }
  return { transport, client };
}

export function threadSubId(transport: BotChatTestTransport): string {
  const sub = transport.sent.find((f) => f.type === "subscribe_thread");
  return sub?.type === "subscribe_thread" ? sub.subId : "";
}

/** Emits a completed bot answer (and caught-up) into the subscribed thread; `machine` as the host relays a remote one. */
export function emitAssistant(transport: BotChatTestTransport, threadId: string, seq: number, messageId: string, text: string, runId = `r-${seq}`, machine?: MachineRef) {
  const at = new Date(Date.UTC(2026, 10, 30, 0, 0, seq)).toISOString();
  const subId = threadSubId(transport);
  const remote = machine ? { machine } : {};
  transport.emit({
    type: "thread_event",
    subId,
    threadId,
    ...remote,
    line: makeLine(seq, at, {
      type: "item.completed",
      runId,
      engineLocator: null,
      item: makeItem(threadId, runId, messageId, at, { type: "assistant_message", messageId, text, streaming: false }),
    }),
  });
  transport.emit({ type: "thread_caught_up", subId, threadId, ...remote, cursor: { epoch: "e1", seq } });
}

export function mountWithHost(client: HostClient, node: ReactNode) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-11-30T00:01:00Z"), desktop: false, build: null }}>
        <ProvidersProvider port={null}>{node}</ProvidersProvider>
      </HostProvider>,
    );
  });
  return {
    host,
    unmount: () => {
      act(() => root.unmount());
      host.remove();
    },
  };
}

/** jsdom gaps the v1 timeline needs (matchMedia, rAF, ResizeObserver). Returns a restore function. */
export function installTimelineDomShims(options: { reducedMotion?: boolean } = {}) {
  const origMatchMedia = window.matchMedia;
  const origRAF = globalThis.requestAnimationFrame;
  const origCAF = globalThis.cancelAnimationFrame;
  const origRO = globalThis.ResizeObserver;
  window.matchMedia = vi.fn((query: string) => ({
    matches: Boolean(options.reducedMotion) && query.includes("prefers-reduced-motion"),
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
  return () => {
    window.matchMedia = origMatchMedia;
    globalThis.requestAnimationFrame = origRAF;
    globalThis.cancelAnimationFrame = origCAF;
    globalThis.ResizeObserver = origRO;
  };
}

