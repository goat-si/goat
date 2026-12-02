// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { WorkerPanel } from "./WorkerPanel.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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

let cleanup: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-01T12:00:10.000Z"));
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.useRealTimers();
  document.body.innerHTML = "";
});

function makeWorkerCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: "Compile release",
    projectId: null,
    botId: "main",
    parent: { threadId: "t-main", byItemId: "sub-1" },
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "running",
    activeRunStartedAt: "2026-12-01T12:00:00.000Z",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

describe("WorkerPanel", () => {
  it("renders native <button type='button'> header controls (zero role='button' divs/svgs) and ticks elapsed time live while running", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cardsSub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;

    const runningCard = makeWorkerCard("t-w1");
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: runningCard });
    transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });

    const onBack = vi.fn();
    const onOpen = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
          <WorkerPanel threadId="t-w1" onBack={onBack} onOpen={onOpen} />
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
      client.close();
    };

    // Zero non-semantic role="button" elements.
    expect(host.querySelectorAll('div[role="button"], svg[role="button"]')).toHaveLength(0);
    const backBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Back to Overview"]');
    const openBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Go to thread"]');
    const closeBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Close thread"]');
    expect(backBtn?.type).toBe("button");
    expect(openBtn?.type).toBe("button");
    expect(closeBtn?.type).toBe("button");

    act(() => {
      backBtn!.click();
      openBtn!.click();
      closeBtn!.click();
    });
    expect(onBack).toHaveBeenCalledTimes(2);
    expect(onOpen).toHaveBeenCalledTimes(1);

    // Live 1s elapsed tick while running: starts at 10s -> advances to 15s -> 1m 10s.
    const meta = host.querySelector<HTMLElement>("[data-worker-meta]");
    expect(meta?.textContent).toBe("Working · 10s · gpt-6.1-sol");

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(meta?.textContent).toBe("Working · 15s · gpt-6.1-sol");

    act(() => {
      vi.advanceTimersByTime(55_000);
    });
    expect(meta?.textContent).toBe("Working · 1m 10s · gpt-6.1-sol");

    // Transitions to idle -> stops ticking and cleans up the interval.
    expect(vi.getTimerCount()).toBeGreaterThanOrEqual(1);
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");
    const idleCard = makeWorkerCard("t-w1", { status: "idle", cardSeq: 2 });
    delete idleCard.activeRunStartedAt;
    act(() => {
      transport.emit({
        type: "card_changed",
        subId: cardsSub.subId,
        card: idleCard,
      });
      vi.advanceTimersByTime(50);
    });
    expect(meta?.textContent).toBe("Done · gpt-6.1-sol");
    expect(clearIntervalSpy).toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });
});
