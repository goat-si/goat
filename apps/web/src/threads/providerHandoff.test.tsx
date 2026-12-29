// @vitest-environment jsdom
// End-to-end tests for cross-provider switching & instant UI handoff feedback in ThreadColumn (ThreadMode.tsx):
// - Host providers frame `providerHandoff: true` unlocks eligible providers on a started thread
// - Optimistic ModelChip update, strict `change_thread` wire payload (no unknown fields), zero stuck pending spinner
// - Rapid consecutive A -> B -> C switches before sending a turn
// - Rollback with clear error notice on refusal
// - Legacy host (omitted `providerHandoff`) preserves the started-thread provider lock
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import { BotChatTestTransport, installTimelineDomShims } from "../bot-home/botChatTestHarness.tsx";
import type { ClientFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let restoreTimeline: () => void;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

beforeEach(() => {
  window.localStorage.clear();
  restoreTimeline = installTimelineDomShims();
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  restoreTimeline();
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
});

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

function switchedCard(instanceId: string, model: string, contextHandoffId: string, cardSeq: number) {
  return startedCard({
    engineRef: null,
    engine: {
      providerInstanceId: instanceId,
      modelSelection: { instanceId, model },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    handoffPending: { contextHandoffId },
    cardSeq,
  });
}

function mountThreadColumn(opts: { providerHandoff?: true }) {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  const renderCard = (card: ThreadCard) => {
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
            <ThreadColumn card={card} onStarted={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
  };

  renderCard(startedCard());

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

  const trigger = document.querySelector<HTMLButtonElement>('[data-model-chip] button[aria-haspopup="dialog"]');
  const openPicker = () => act(() => trigger?.click());
  return { transport, renderCard, changeCommands, trigger, openPicker };
}

function providerTab(name: string) {
  return document.querySelector<HTMLButtonElement>(`button[aria-label="${name}"]`);
}

function modelRow(name: string) {
  return [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((row) =>
    row.textContent?.includes(name),
  );
}

function pickModel(row: HTMLButtonElement | undefined) {
  return act(async () => {
    row?.click();
    await Promise.resolve();
  });
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("ThreadColumn cross-provider handoff flow (G16)", () => {
  it("switches providers via change_thread with instant optimistic chip update, strict wire payload, and staged handoff ready state (no stuck spinner)", async () => {
    const { transport, renderCard, changeCommands, trigger, openPicker } = mountThreadColumn({ providerHandoff: true });
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("6.1 Sol");

    openPicker();

    // Switch tab to Claude (unlocked because host advertised providerHandoff: true).
    const claudeRail = providerTab("Claude");
    expect(claudeRail).not.toBeNull();
    expect(claudeRail?.hasAttribute("data-locked-out")).toBe(false);
    act(() => claudeRail?.click());
    expect(document.querySelector("[data-handoff-hint]")?.textContent).toBe("Context carries on next message");

    // Pick Claude Opus 5.5 -> chip updates optimistically BEFORE host replies.
    const claudeOpusBtn = modelRow("Claude Opus 5.5");
    expect(claudeOpusBtn).not.toBeNull();
    expect(claudeOpusBtn?.disabled).toBe(false);

    await pickModel(claudeOpusBtn);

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
    renderCard(switchedCard("claudeAgent", "claude-opus-5-5", "handoff-1", 3));

    expect(trigger?.textContent).toContain("Opus 5.5");
    expect(document.body.textContent).not.toContain("Applying model…");
    expect(document.querySelector("[data-handoff-ready]")?.textContent).toBe("Context carries on next message");
  });

  it("handles rapid consecutive A -> B -> C switches without flashing intermediate provider or leaving stuck pending state", async () => {
    const { transport, renderCard, changeCommands, trigger, openPicker } = mountThreadColumn({ providerHandoff: true });
    openPicker();

    // Pick B (Claude Opus 5.5).
    act(() => providerTab("Claude")?.click());
    await pickModel(modelRow("Claude Opus 5.5"));
    expect(trigger?.textContent).toContain("Opus 5.5");

    // Immediately pick C (OpenCode -> Big Pickle) while B is still in flight.
    act(() => providerTab("OpenCode")?.click());
    const openCodeBtn = modelRow("Big Pickle");
    expect(openCodeBtn).not.toBeNull();
    await pickModel(openCodeBtn);

    // Chip immediately shows C (Big Pickle).
    expect(trigger?.textContent).toContain("Big Pickle");
    expect(changeCommands()).toHaveLength(1); // C is queued behind B in order.

    // Resolve B -> card briefly reflects B, chip MUST stay on C and NOT flash back to B.
    const cmdB = changeCommands()[0]!;
    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmdB.reqId, ok: true, value: { threadId: "t-started" } });
      await Promise.resolve();
      await Promise.resolve();
    });
    renderCard(switchedCard("claudeAgent", "claude-opus-5-5", "handoff-b", 3));
    expect(trigger?.textContent).toContain("Big Pickle");

    // Now C was sent in order; resolve C and update card to C.
    const cmdsAfterB = changeCommands();
    expect(cmdsAfterB).toHaveLength(2);
    expect(cmdsAfterB[1]!.modelSelection).toMatchObject({ instanceId: "opencode", model: "opencode/big-pickle" });

    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmdsAfterB[1]!.reqId, ok: true, value: { threadId: "t-started" } });
      await Promise.resolve();
    });
    renderCard(switchedCard("opencode", "opencode/big-pickle", "handoff-c", 4));

    expect(trigger?.textContent).toContain("Big Pickle");
    expect(document.body.textContent).not.toContain("Applying model…");
    expect(document.querySelector("[data-handoff-ready]")?.textContent).toBe("Context carries on next message");
  });

  it("rolls back optimistically updated chip with clear error notice when host rejects change_thread", async () => {
    const { transport, changeCommands, trigger, openPicker } = mountThreadColumn({ providerHandoff: true });
    openPicker();
    act(() => providerTab("Claude")?.click());
    await pickModel(modelRow("Claude Opus 5.5"));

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
    const { openPicker } = mountThreadColumn({});
    openPicker();

    const claudeLocked = document.querySelector<HTMLButtonElement>('button[data-locked-out][aria-label*="Claude"]');
    expect(claudeLocked).not.toBeNull();
    expect(claudeLocked?.getAttribute("aria-label")).toContain("Start a new thread to switch providers.");
    expect(document.querySelector("[data-handoff-hint]")).toBeNull();
  });
});
