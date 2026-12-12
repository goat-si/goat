// @vitest-environment jsdom
// Verifies thread context chip drag-and-drop end-to-end through ThreadColumn (ThreadMode.tsx) and BotChat (App.tsx):
// - self-drop filtering and card title resolution
// - strict @goat2/contracts-rs ClientFrame send_input payloads (no invented wire fields)
// - the disabled plan-mode switch hides its control; bot behavior stays unchanged
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BotChat } from "../app/BotChat.tsx";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_CONTEXT_DRAG_MIME = "application/x-goat-thread-context";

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
  close() {}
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

function mountWithClient(client: HostClient, element: ReactNode): HTMLDivElement {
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
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

/** True when a person would see a Build or Plan mode button in the composer. */
function hasBuildPlanControl(composer: HTMLElement): boolean {
  return Array.from(composer.querySelectorAll("button")).some((button) => {
    const label = (button.getAttribute("aria-label") ?? "").toLowerCase();
    const textLabel = (button.textContent ?? "").trim();
    return label.includes("plan mode") || textLabel === "Build" || textLabel === "Plan";
  });
}

const ALLOWED_SEND_INPUT_KEYS = new Set([
  "type",
  "reqId",
  "clientRequestId",
  "threadId",
  "text",
  "mode",
  "attachments",
  "contextRecords",
  "workspaceStrategy",
]);

describe("ThreadColumn & BotChat thread context chip drop", () => {
  it("drops thread context chips in ThreadColumn (filtering self-drop) and emits strictly schema-valid send_input frames", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cardA = makeCard("t-active", "Active Thread");
    const cardB = makeCard("t-other", "Auth Migration Plan", { cardSeq: 2 });

    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    if (cardsSub && cardsSub.type === "subscribe_cards") {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: cardA });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: cardB });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSub.subId,
        cursor: { epoch: "e1", cardSeq: 2 },
      });
    }

    const host = mountWithClient(
      client,
      createElement(ThreadColumn, { card: cardA, onStarted: () => {} }),
    );

    const composer = host.querySelector<HTMLElement>("[data-goat2-composer]")!;
    const surface = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const textbox = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    // While the plan-mode switch is off, the control and Shift+Tab mode change stay unavailable.
    expect(hasBuildPlanControl(composer)).toBe(false);
    await act(async () => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(hasBuildPlanControl(composer)).toBe(false);
    expect(composer.hasAttribute("data-interaction-mode")).toBe(false);

    // Drop two threads: self (t-active, should be ignored) + t-other (title omitted -> resolved from host card!)
    const dt = {
      types: [THREAD_CONTEXT_DRAG_MIME],
      files: [],
      dropEffect: "",
      getData: (type: string) =>
        type === THREAD_CONTEXT_DRAG_MIME
          ? JSON.stringify([{ threadId: "t-active" }, { threadId: "t-other" }])
          : "",
    };
    const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(dropEvent, "dataTransfer", { value: dt });
    await act(async () => {
      surface.dispatchEvent(dropEvent);
    });

    // Only t-other was inserted, with title resolved from cardB
    expect(host.querySelectorAll('[data-composer-chip="thread"]').length).toBe(1);

    // Send the message and verify strict @goat2/contracts-rs send_input wire payload
    await act(async () => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
      );
    });

    const sendFrames = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sendFrames).toHaveLength(1);
    const frame = sendFrames[0]!;
    expect(frame.threadId).toBe("t-active");
    expect(frame.text).toBe("[Thread: Auth Migration Plan](thread:t-other)");
    expect(frame.text).not.toContain("goat-context://");
    expect(frame.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "t-other",
        title: "Auth Migration Plan",
      },
    ]);
    // Strict @goat2/contracts-rs check: ZERO unknown/invented keys.
    for (const key of Object.keys(frame)) {
      expect(ALLOWED_SEND_INPUT_KEYS.has(key), `Unexpected SendInput key: ${key}`).toBe(true);
    }
  });

  it("wires thread chip drop in BotChat with its Runtime mode picker, no Build/Plan control, and no invalid wire keys", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const botCard = makeCard("t-bot-1", "GOAT", { kind: "bot", botId: "main", followUpMode: "followup" });
    const refCard = makeCard("t-ref-9", "Deploy Checklist", { cardSeq: 2 });

    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    if (cardsSub && cardsSub.type === "subscribe_cards") {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: botCard });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: refCard });
      transport.emit({
        type: "cards_caught_up",
        subId: cardsSub.subId,
        cursor: { epoch: "e1", cardSeq: 2 },
      });
    }

    const bot: BotRowData = {
      botId: "main",
      name: "GOAT",
      purpose: "Chief of staff",
      role: "main",
      face: { shape: "squircle", color: "goat", goat: true },
      threadId: "t-bot-1",
      card: botCard,
      state: "idle",
      line: "",
      updatedAt: "2026-12-01T00:00:01Z",
    };

    const host = mountWithClient(
      client,
      createElement(BotChat, { bot, onOpenTask: () => {} }),
    );

    const composer = host.querySelector<HTMLElement>('[data-goat2-composer][data-composer-variant="bot"]')!;
    const surface = composer.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
    const textbox = composer.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;

    // BotChat carries the bot's Runtime mode picker (FEAT-4407-BOT-RUNTIME-MODE)
    expect(composer.querySelector('[aria-label="Runtime mode"]')).not.toBeNull();
    // No Build/Plan interaction mode control either
    expect(hasBuildPlanControl(composer)).toBe(false);

    // Drop thread context chip into BotChat composer and submit
    const dt = {
      types: [THREAD_CONTEXT_DRAG_MIME],
      files: [],
      dropEffect: "",
      getData: (type: string) =>
        type === THREAD_CONTEXT_DRAG_MIME ? JSON.stringify({ threadId: "t-ref-9" }) : "",
    };
    const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(dropEvent, "dataTransfer", { value: dt });
    await act(async () => {
      surface.dispatchEvent(dropEvent);
    });
    expect(host.querySelectorAll('[data-composer-chip="thread"]').length).toBe(1);

    await act(async () => {
      textbox.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
      );
    });

    const sendFrames = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input",
    );
    expect(sendFrames).toHaveLength(1);
    const frame = sendFrames[0]!;
    expect(frame.threadId).toBe("t-bot-1");
    expect(frame.text).toBe("[Thread: Deploy Checklist](thread:t-ref-9)");
    expect(frame.contextRecords).toEqual([
      {
        kind: "thread",
        mentionId: "thread_1",
        threadId: "t-ref-9",
        title: "Deploy Checklist",
      },
    ]);
    for (const key of Object.keys(frame)) {
      expect(ALLOWED_SEND_INPUT_KEYS.has(key), `Unexpected BotChat SendInput key: ${key}`).toBe(true);
    }
  });
});
