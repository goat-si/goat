// @vitest-environment jsdom
// End-to-end tests for cross-provider switching & instant UI handoff feedback in ThreadColumn (ThreadMode.tsx):
// - Host providers frame `providerHandoff: true` unlocks eligible providers on a started thread
// - Optimistic ModelChip update, strict `change_thread` wire payload (no unknown fields), zero stuck pending spinner
// - Rapid consecutive A -> B -> C switches before sending a turn
// - Rollback with clear error notice on refusal
// - Legacy host (omitted `providerHandoff`) preserves the started-thread provider lock
import { act } from "react";
import { readPersistedLastUsedModel, writePersistedLastUsedModel } from "../newThreadDraft.ts";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort.ts";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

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
  HTMLElement.prototype.scrollIntoView = vi.fn();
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
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
});

class ScriptedTransport implements Transport {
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

function handoffEntries(): ServerProviderEntry[] {
  return demoProviderEntries("2026-12-01T00:00:00Z").map((entry) => {
    const { message: _drop, ...probeRest } = entry.probe;
    return {
      ...entry,
      capabilities: {
        ...entry.capabilities,
        sessions: {
          ...entry.capabilities.sessions,
          supportsProviderSwitchingViaHandoff: true,
        },
      },
      ...(entry.instanceId === "claudeAgent"
        ? {
            probe: {
              ...probeRest,
              status: "ready" as const,
              auth: { status: "authenticated" as const },
            },
          }
        : {}),
    };
  });
}

function startedCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: "t-started",
    kind: "user",
    title: "Started thread",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: { driver: "codex", id: "sess-1" },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "Finished initial step.",
    latestRunCompletedAt: "2026-12-01T00:00:00Z",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 2,
    cardSeq: 2,
    ...patch,
  } as ThreadCard;
}

function mountThreadColumn(opts: { providerHandoff?: true; card?: ThreadCard }) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  let currentCard = opts.card ?? startedCard();

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  const renderCard = (nextCard: ThreadCard) => {
    currentCard = nextCard;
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
            <ThreadColumn card={currentCard} onStarted={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
  };

  renderCard(currentCard);

  const providersSub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers",
  );
  if (!providersSub) throw new Error("Expected subscribe_providers frame");

  act(() => {
    transport.emit({
      type: "providers",
      subId: providersSub.subId,
      providers: handoffEntries(),
      ...(opts.providerHandoff ? { providerHandoff: true } : {}),
    });
  });

  cleanup = () => {
    act(() => {
      port.dispose();
      root.unmount();
    });
    host.remove();
    client.close();
  };

  const changeCommands = () =>
    transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "change_thread" }> => f.type === "change_thread",
    );

  return { transport, client, renderCard, changeCommands };
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("ThreadColumn cross-provider handoff flow (G16)", () => {
  it("switches providers via change_thread with instant optimistic chip update, strict wire payload, and staged handoff ready state (no stuck spinner)", async () => {
    const { transport, renderCard, changeCommands } = mountThreadColumn({ providerHandoff: true });

    const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("6.1 Sol");

    act(() => {
      trigger?.click();
    });

    // Switch tab to Claude (unlocked because host advertised providerHandoff: true).
    const claudeRail = document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]');
    expect(claudeRail).not.toBeNull();
    expect(claudeRail?.hasAttribute("data-locked-out")).toBe(false);
    act(() => {
      claudeRail?.click();
    });
    expect(document.querySelector("[data-handoff-hint]")?.textContent).toBe("Context carries on next message");

    // Pick Claude Opus 5.5 -> chip updates optimistically BEFORE host replies.
    const claudeOpusBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Claude Opus 5.5"),
    );
    expect(claudeOpusBtn).not.toBeNull();
    expect(claudeOpusBtn?.disabled).toBe(false);

    await act(async () => {
      claudeOpusBtn?.click();
      await Promise.resolve();
    });

    expect(trigger?.textContent).toContain("Opus 5.5");
    expect(document.body.textContent).toContain("Applying model…");

    // Verify exact change_thread wire payload (no invented/unknown fields).
    const cmds = changeCommands();
    expect(cmds).toHaveLength(1);
    expect(Object.keys(cmds[0]!).sort()).toEqual(["clientRequestId", "modelSelection", "reqId", "threadId", "type"]);
    expect(cmds[0]!.modelSelection).toEqual({ instanceId: "claudeAgent", model: "claude-opus-5-5" });

    // Host confirms change_thread -> applying clears immediately, chip stays on Opus 5.5 even before card update.
    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmds[0]!.reqId, ok: true, value: { threadId: "t-started" } });
      await Promise.resolve();
    });

    expect(document.body.textContent).not.toContain("Applying model…");
    expect(trigger?.textContent).toContain("Opus 5.5");

    // Host updates card with provider.switched result (engine moved, engineRef cleared, handoffPending staged).
    renderCard(
      startedCard({
        engineRef: null,
        engine: {
          providerInstanceId: "claudeAgent",
          modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
          runtimeMode: "full-access",
          cwd: "/tmp/demo",
        },
        handoffPending: { contextHandoffId: "handoff-1" },
        cardSeq: 3,
      }),
    );

    expect(trigger?.textContent).toContain("Opus 5.5");
    expect(document.body.textContent).not.toContain("Applying model…");
    expect(document.querySelector("[data-handoff-ready]")?.textContent).toBe("Context carries on next message");
  });

  it("handles rapid consecutive A -> B -> C switches without flashing intermediate provider or leaving stuck pending state", async () => {
    const { transport, renderCard, changeCommands } = mountThreadColumn({ providerHandoff: true });

    const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]');
    act(() => {
      trigger?.click();
    });

    // Pick B (Claude Opus 5.5).
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')?.click();
    });
    const claudeBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Claude Opus 5.5"),
    );
    await act(async () => {
      claudeBtn?.click();
      await Promise.resolve();
    });
    expect(trigger?.textContent).toContain("Opus 5.5");

    // Immediately pick C (Cursor -> Composer 2) while B is still in flight.
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Cursor"]')?.click();
    });
    const cursorBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Composer 2"),
    );
    expect(cursorBtn).not.toBeNull();
    await act(async () => {
      cursorBtn?.click();
      await Promise.resolve();
    });

    // Chip immediately shows C (Composer 2).
    expect(trigger?.textContent).toContain("Composer 2");
    expect(changeCommands()).toHaveLength(1); // C is queued behind B in order.

    // Resolve B -> card briefly reflects B, chip MUST stay on C and NOT flash back to B.
    const cmdB = changeCommands()[0]!;
    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmdB.reqId, ok: true, value: { threadId: "t-started" } });
      await Promise.resolve();
      await Promise.resolve();
    });
    renderCard(
      startedCard({
        engineRef: null,
        engine: {
          providerInstanceId: "claudeAgent",
          modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
          runtimeMode: "full-access",
          cwd: "/tmp/demo",
        },
        handoffPending: { contextHandoffId: "handoff-b" },
        cardSeq: 3,
      }),
    );
    expect(trigger?.textContent).toContain("Composer 2");

    // Now C was sent in order; resolve C and update card to C.
    const cmdsAfterB = changeCommands();
    expect(cmdsAfterB).toHaveLength(2);
    expect(cmdsAfterB[1]!.modelSelection).toMatchObject({ instanceId: "cursor", model: "composer-2" });

    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmdsAfterB[1]!.reqId, ok: true, value: { threadId: "t-started" } });
      await Promise.resolve();
    });
    renderCard(
      startedCard({
        engineRef: null,
        engine: {
          providerInstanceId: "cursor",
          modelSelection: { instanceId: "cursor", model: "composer-2", options: [{ id: "fastMode", value: false }] },
          runtimeMode: "full-access",
          cwd: "/tmp/demo",
        },
        handoffPending: { contextHandoffId: "handoff-c" },
        cardSeq: 4,
      }),
    );

    expect(trigger?.textContent).toContain("Composer 2");
    expect(document.body.textContent).not.toContain("Applying model…");
    expect(document.querySelector("[data-handoff-ready]")?.textContent).toBe("Context carries on next message");
  });

  it.each(["google_ai_transfer_blocked", "google_ai_transfer_consent_required"])(
    "keeps the last accepted model and offers an unsent draft on %s",
    async (reason) => {
      const previous = readPersistedLastUsedModel();
      const openNewThread = vi.fn();
      installPalettePort({ openNewThread } as unknown as PaletteHostPort);
      try {
        writePersistedLastUsedModel(null);
        const { transport, changeCommands } = mountThreadColumn({ providerHandoff: true });
        const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]')!;
        act(() => trigger.click());
        act(() => document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')!.click());
        await act(async () => {
          [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")]
            .find((b) => b.textContent?.includes("Claude Opus 5.5"))!.click();
        });
        const cmd = changeCommands()[0]!;
        await act(async () => {
          transport.emit({
            type: "command_result", reqId: cmd.reqId, ok: false,
            error: {
              code: "permission_denied", message: "Switch refused", retryable: false,
              ...(reason === "google_ai_transfer_blocked"
                ? { reason: "not_allowed", details: { googleAiTransfer: reason } }
                : { reason }),
            },
          });
        });
        expect(trigger.textContent).toContain("6.1 Sol");
        expect(readPersistedLastUsedModel()).toBeNull();
        expect(openNewThread).not.toHaveBeenCalled();
        const recovery = document.querySelector<HTMLElement>("[data-workspace-switch-refusal]")!;
        expect(recovery.textContent).toContain(reason === "google_ai_transfer_blocked" ? "cannot receive" : "permission");
        const before = transport.sent.length;
        act(() => recovery.querySelector("button")!.click());
        expect(openNewThread).toHaveBeenCalledExactlyOnceWith({ intent: "default" });
        expect(transport.sent).toHaveLength(before);
      } finally {
        act(() => { installPalettePort(null); writePersistedLastUsedModel(previous); });
      }
    },
  );

  it("rolls back optimistically updated chip with clear error notice when host rejects change_thread", async () => {
    const { transport, changeCommands } = mountThreadColumn({ providerHandoff: true });

    const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]');
    act(() => {
      trigger?.click();
    });
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')?.click();
    });
    const claudeBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Claude Opus 5.5"),
    );
    await act(async () => {
      claudeBtn?.click();
      await Promise.resolve();
    });

    expect(trigger?.textContent).toContain("Opus 5.5");
    const cmd = changeCommands()[0]!;

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: cmd.reqId,
        ok: false,
        error: {
          code: "conflict",
          reason: "thread_running",
          message: "The thread is running; switch providers once it is idle.",
          retryable: true,
        },
      });
      await Promise.resolve();
    });

    // Rolled back cleanly to Codex GPT-6.1 Sol with clear alert and no stuck applying state.
    expect(trigger?.textContent).toContain("6.1 Sol");
    expect(document.body.textContent).not.toContain("Applying model…");
    const alert = document.querySelector<HTMLElement>('[data-model-chip] [role="alert"]');
    expect(alert?.textContent).toBe("The thread is running; switch providers once it is idle.");
  });

  it("preserves the hard provider lock when connected to a host that does not advertise providerHandoff", () => {
    mountThreadColumn({});

    const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]');
    act(() => {
      trigger?.click();
    });

    const claudeLocked = document.querySelector<HTMLButtonElement>('button[data-locked-out][aria-label*="Claude"]');
    expect(claudeLocked).not.toBeNull();
    expect(claudeLocked?.getAttribute("aria-label")).toContain("Start a new thread to switch providers.");
    expect(document.querySelector("[data-handoff-hint]")).toBeNull();
  });
});
