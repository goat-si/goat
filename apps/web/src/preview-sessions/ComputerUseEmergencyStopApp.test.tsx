// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadWorkspaceRoutes } from "../app/workspaceRoutes.tsx";
import { ComputerUseEmergencyStopCoordinator } from "./ComputerUseEmergencyStopCoordinator.tsx";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { SETTINGS_GENERAL_PATH } from "../settings/SettingsMode.tsx";

class StubTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_projects") {
      this.emit({ type: "projects", subId: frame.subId, projects: [] });
    }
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

  open(): void {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }

  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }

  close(): void {
    for (const cb of this.stateCbs) cb("closed");
  }
}

let cleanup: (() => void) | null = null;

// As main.tsx: the bots and threads route chunks (app/workspaceRoutes.tsx) load before the first render.
beforeAll(async () => {
  await Promise.all([preloadWorkspaceRoutes(), ComputerUseEmergencyStopCoordinator.preload()]);
}, 30_000);

beforeEach(() => {
  if (!("fonts" in document)) {
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: { addEventListener() {}, removeEventListener() {}, ready: Promise.resolve() },
    });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  window.localStorage.clear();
  if (typeof window.ResizeObserver === "undefined") {
    Object.defineProperty(window, "ResizeObserver", {
      configurable: true,
      value: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    });
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: (query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
});

type Cards = ReturnType<HostClient["getSnapshot"]>["state"]["cards"];
/** Sends card frames and waits until the client told its subscribers: it publishes cards in batches (CARD_PUBLISH_MS), then notifies. */
const publishCards = (client: HostClient, send: () => void, published: (cards: Cards) => boolean) =>
  act(() => new Promise<void>((resolve) => {
    const off = client.subscribe(() => {
      if (!published(client.getSnapshot().state.cards)) return;
      off();
      resolve();
    });
    send();
  }));

describe("App-lifetime ComputerUseEmergencyStopCoordinator", () => {
  it("keeps Escape emergency stop active across browser thread, new draft, and settings while background desktop control runs, and disarms after desktop control finishes", async () => {
    const transport = new StubTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const stopComputerUseSpy = vi.spyOn(client, "stopComputerUse").mockResolvedValue({
      ok: true,
      state: { emergencyStopped: false, reason: null, stoppedAt: null },
    } as never);
    const ui = new (UiStore as unknown as new (initial: { mode: string; threadId: string }) => UiStore)({ mode: "threads", threadId: "tab-thread" });
    const host = { client, now: () => new Date(), desktop: false, build: null };

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      transport.close();
      container.remove();
    };

    await act(async () => {
      root.render(createElement(HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>, { value: host }, createElement(App, { ui, scene: null })));
    });
    await act(async () => {
      transport.open();
    });

    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    expect(cardsSub).toBeDefined();
    if (!cardsSub || cardsSub.type !== "subscribe_cards") return;

    const appCard: ThreadCard = {
      ...thread_card__example,
      id: "app-thread",
      title: "Desktop task",
      activeRunId: "run-app",
      status: "running",
      archivedAt: null,
      fenced: null,
      machine: null,
      cardSeq: 1,
    } as unknown as ThreadCard;
    const tabCard: ThreadCard = {
      ...thread_card__example,
      id: "tab-thread",
      title: "Browser task",
      activeRunId: "run-tab",
      status: "running",
      archivedAt: null,
      fenced: null,
      machine: null,
      cardSeq: 2,
    } as unknown as ThreadCard;

    await publishCards(client, () => {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: appCard });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: tabCard });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 2 } });
    }, (cards) => cards["app-thread"]?.activeRunId === "run-app" && cards["tab-thread"]?.activeRunId === "run-tab");

    // app-thread runs in the background: this client has no subscription to it, so the host sends neither its cursor nor its calls.
    expect(transport.sent.some((f) => f.type === "subscribe_thread" && f.threadId === "app-thread")).toBe(false);

    // 1. Viewing browser thread (tab-thread): bare Escape does NOT trigger stopComputerUse,
    // while Cmd+Shift+Escape triggers host-wide stopComputerUse (and preempts stop_turn).
    const commandSpy = vi.spyOn(client, "command");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(stopComputerUseSpy).not.toHaveBeenCalled();

    commandSpy.mockClear();
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(stopComputerUseSpy).toHaveBeenCalledTimes(1);
    expect(stopComputerUseSpy).toHaveBeenLastCalledWith("Stopped computer use");
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "stop_thread" }));

    // 2. Switch to New Thread draft (unmounts V1StartedThreadCanvas & PreviewSessionStack):
    // Panic chord MUST STILL trigger stopComputerUse while background desktop automation runs.
    stopComputerUseSpy.mockClear();
    await act(async () => {
      ui.set({ mode: "threads", threadId: null });
    });
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: ".", code: "Period", metaKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(stopComputerUseSpy).toHaveBeenCalledTimes(1);
    expect(stopComputerUseSpy).toHaveBeenLastCalledWith("Stopped computer use");

    // 3. Switch to Settings (unmounts ThreadMode entirely):
    // Panic chord MUST STILL trigger stopComputerUse while background desktop automation runs.
    stopComputerUseSpy.mockClear();
    await act(async () => {
      ui.set({ mode: "settings", settingsPath: SETTINGS_GENERAL_PATH, settingsSearch: {} });
    });
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", code: "Escape", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(stopComputerUseSpy).toHaveBeenCalledTimes(1);
    expect(stopComputerUseSpy).toHaveBeenLastCalledWith("Stopped computer use");

    // 4. Both runs end: nothing can control the desktop, so the panic chord in Settings no longer calls stopComputerUse.
    stopComputerUseSpy.mockClear();
    await publishCards(client, () => {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...appCard, activeRunId: null, status: "idle", cardSeq: 3 } as unknown as ThreadCard });
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...tabCard, activeRunId: null, status: "idle", cardSeq: 4 } as unknown as ThreadCard });
    }, (cards) => !cards["app-thread"]?.activeRunId && !cards["tab-thread"]?.activeRunId);
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(stopComputerUseSpy).not.toHaveBeenCalled();
  });
});
