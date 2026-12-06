// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentEntry } from "./model.ts";
import { AgentDetail, type AgentDetailData, type LoadAgentDetail } from "./AgentDetail.tsx";
import { loadNativeAgentDetail } from "./loadNativeDetail.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { memoryStorage } from "../host/outbox.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./AgentTranscript", () => ({
  AgentTranscript: ({ data }: { data: Extract<AgentDetailData, { kind: "available" }> }) =>
    createElement(
      "div",
      { "data-testid": "mock-transcript" },
      `${data.activity ?? ""}|${data.finalResponse ?? ""}|${data.subagentActivity?.steps.map((s) => s.text ?? s.tools?.join(",") ?? s.kind).join(";") ?? ""}`,
    ),
}));

vi.mock("@v1/surfaces", async () => {
  const React = await import("react");
  return {
    V1ProviderSubagentRow: () => createElement("div", { "data-testid": "mock-provider-row" }),
    // The detail header's status (AgentRowStatus) and provider face (AgentAvatar).
    V1AgentTimeLabel: () => null,
    V1AgentProviderIcon: () => null,
    V1BotFaceAt: () => null,
    V1Boundary: ({ children }: { children?: unknown }) => createElement("div", null, children as never),
    hasActiveComputerUseStrip: () => false,
    ThreadComputerUseStrip: () => null,
    V1ThreadComposer: ({ input, picker, send, statusStrip, drawer }: {
      input?: unknown;
      picker?: unknown;
      send?: unknown;
      statusStrip?: unknown;
      drawer?: unknown;
    }) => createElement("div", { "data-goat2-composer": "" }, statusStrip as never, drawer as never, input as never, picker as never, send as never),
    useV1RequestDock: ({ openRequests }: { openRequests: ReadonlyArray<{ readonly requestId: string; readonly summary: string }> }) => ({
      active: openRequests.length > 0 ? "approval" : null,
      activeRequestId: openRequests[0]?.requestId ?? null,
      drawer: openRequests.length > 0 ? createElement("div", { "data-child-inline-dock": openRequests[0]?.requestId }, openRequests[0]?.summary) : null,
      placeholder: null,
      inputDisabled: false,
      primary: null,
      onInput: () => {},
      submit: async () => true,
      missingItems: false,
      error: null,
      cuaState: "idle" as const,
    }),
    V1ComposerEditor: React.forwardRef(function MockComposerEditor(
      { value, placeholder, ariaLabel, disabled, onChange }: {
        value: string;
        placeholder: string;
        ariaLabel?: string;
        disabled?: boolean;
        onChange: (next: string) => void;
      },
      ref,
    ) {
      const latestRef = React.useRef(value);
      latestRef.current = value;
      React.useImperativeHandle(ref, () => ({
        focus: () => {},
        focusAtEnd: () => {},
        insertText: () => {},
        insertTextAtCursor: () => {},
        insertChips: () => {},
        getValue: () => latestRef.current,
        getContextRecords: () => [],
        setValue: (next: string) => {
          latestRef.current = next;
          onChange(next);
        },
        isCaretAtVisualEdge: () => false,
        replaceTriggerWithChip: () => {},
        replaceTriggerWithText: () => {},
        clearTrigger: () => {},
      }));
      return createElement("textarea", {
        "data-goat2-composer-editor": "true",
        "aria-label": ariaLabel,
        placeholder,
        disabled,
        value,
        onChange: (event: { target: { value: string } }) => onChange(event.target.value),
      });
    }),
  };
});

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function makeNativeAgent(overrides: Partial<AgentEntry> = {}): AgentEntry {
  return {
    key: "native:t-1:codex:sub-1",
    origin: "provider_native",
    parentThreadId: "t-1",
    childThreadId: null,
    itemId: "item-1",
    runId: "run-1",
    driver: "codex",
    subagentId: "sub-1",
    title: "Galileo",
    task: "Inspect code",
    providerInstanceId: "codex",
    model: "gpt-5",
    effort: null,
    lifecycle: "running",
    needsYou: false,
    createdAt: Date.parse("2026-12-01T10:00:00Z"),
    updatedAt: Date.parse("2026-12-01T10:00:01Z"),
    summary: null,
    canOpen: false,
    canStop: true,
    canOpenDetail: true,
    ...overrides,
  };
}

describe("AgentDetail native refresh without loading flicker", () => {
  it("shows a retry when an already loaded remote detail loses its stream", async () => {
    let update: ((data: AgentDetailData) => void) | undefined;
    const loadDetail = vi.fn<LoadAgentDetail>(async (_agent, _signal, onUpdate) => {
      update = onUpdate;
      return { kind: "available", activity: "Live", finalResponse: null };
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    act(() => root.render(createElement(AgentDetail, {
      agent: makeNativeAgent({ origin: "app_owned", childThreadId: "child" }),
      visible: true, loadDetail, onBack: vi.fn(), onOpenThread: vi.fn(),
    })));
    await vi.waitFor(() => expect(container.querySelector('[data-testid="mock-transcript"]')).not.toBeNull());
    act(() => update?.({ kind: "error", message: "Peer A is offline or unreachable" }));
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Peer A is offline or unreachable");
    const retry = [...container.querySelectorAll("button")].find(button => button.textContent?.includes("Retry"));
    expect(retry).toBeDefined();
    act(() => retry!.click());
    await vi.waitFor(() => expect(loadDetail).toHaveBeenCalledTimes(2));
  });

  it("keeps rendered subagentActivity visible across updatedAt/lifecycle refreshes instead of flickering back to Loading activity…", async () => {
    let resolveSecond!: (data: AgentDetailData) => void;
    let calls = 0;
    const loadDetail = vi.fn<LoadAgentDetail>(async () => {
      calls += 1;
      if (calls === 1) {
        return {
          kind: "available",
          activity: "Step 1",
          finalResponse: null,
          subagentActivity: { truncated: false, steps: [{ kind: "model", text: "Searching files" }] },
        };
      }
      return new Promise<AgentDetailData>((resolve) => {
        resolveSecond = resolve;
      });
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const agent1 = makeNativeAgent();
    act(() => {
      root.render(
        createElement(AgentDetail, {
          agent: agent1,
          visible: true,
          loadDetail,
          onBack: vi.fn(),
          onOpenThread: vi.fn(),
        }),
      );
    });

    await vi.waitFor(() => {
      expect(container.querySelector('[data-testid="mock-transcript"]')?.textContent).toContain("Searching files");
    });

    // Re-render same native agent with newer updatedAt while still running: must NOT flash "Loading activity…".
    const agent2 = makeNativeAgent({ updatedAt: Date.parse("2026-12-01T10:00:05Z") });
    act(() => {
      root.render(
        createElement(AgentDetail, {
          agent: agent2,
          visible: true,
          loadDetail,
          onBack: vi.fn(),
          onOpenThread: vi.fn(),
        }),
      );
    });

    await vi.waitFor(() => expect(loadDetail).toHaveBeenCalledTimes(2));
    expect(container.textContent).not.toContain("Loading activity…");
    expect(container.querySelector('[data-testid="mock-transcript"]')?.textContent).toContain("Searching files");

    // When the second fetch resolves with updated subagentActivity, it updates in place.
    await act(async () => {
      resolveSecond({
        kind: "available",
        activity: "Step 2",
        finalResponse: "All done",
        subagentActivity: { truncated: false, steps: [{ kind: "model", text: "Found root cause" }] },
      });
    });
    expect(container.querySelector('[data-testid="mock-transcript"]')?.textContent).toContain("Found root cause");
    expect(container.querySelector('[data-testid="mock-transcript"]')?.textContent).toContain("All done");
  });

  it("passes runId to get_turn_item, forwards subagentActivity, and polls via onUpdate until settled", async () => {
    vi.useFakeTimers();
    try {
      let pollCount = 0;
      const command = vi.fn(async () => {
        pollCount += 1;
        return {
          ok: true,
          value: {
            turnItem: {
              id: "item-1",
              threadId: "t-1",
              runId: "run-1",
              providerThreadId: null,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: 0,
              status: pollCount === 1 ? "running" : "completed",
              title: "Galileo",
              startedAt: "2026-12-01T10:00:00Z",
              completedAt: pollCount === 1 ? null : "2026-12-01T10:00:04Z",
              updatedAt: "2026-12-01T10:00:04Z",
              type: "subagent",
              subagentId: "sub-1",
              origin: "provider_native",
              driver: "codex",
              providerInstanceId: "codex",
              childThreadId: null,
              prompt: "Inspect code",
              progress: pollCount === 1 ? "Reading files" : "Done",
              result: pollCount === 1 ? null : "Fixed bug",
            },
            subagentActivity: {
              truncated: false,
              steps:
                pollCount === 1
                  ? [{ kind: "model", text: "Step one" }]
                  : [
                      { kind: "model", text: "Step one" },
                      { kind: "tool_output", tools: ["read_file"], text: "ok" },
                    ],
            },
          },
        };
      });
      const controller = new AbortController();
      const updates: AgentDetailData[] = [];
      const initial = await loadNativeAgentDetail(
        { command: command as never },
        "t-1",
        makeNativeAgent({ runId: "run-1", itemId: "item-1", lifecycle: "running" }),
        controller.signal,
        (next) => updates.push(next),
        "Unavailable",
        500,
      );

      expect(command).toHaveBeenCalledWith({
        type: "get_turn_item",
        threadId: "t-1",
        itemId: "item-1",
        runId: "run-1",
      });
      expect(initial.kind).toBe("available");
      if (initial.kind === "available") {
        expect(initial.subagentActivity?.steps).toEqual([{ kind: "model", text: "Step one" }]);
      }

      // Advance one poll interval -> receives settled update with 2 steps and stops polling.
      await vi.advanceTimersByTimeAsync(500);
      expect(updates).toHaveLength(1);
      const latest = updates[0];
      expect(latest?.kind).toBe("available");
      if (latest?.kind === "available") {
        expect(latest.finalResponse).toBe("Fixed bug");
        expect(latest.subagentActivity?.steps).toHaveLength(2);
      }

      // Further timer ticks do not poll after settlement.
      await vi.advanceTimersByTimeAsync(2000);
      expect(command).toHaveBeenCalledTimes(2);
      controller.abort();
    } finally {
      vi.useRealTimers();
    }
  });

  it("mounts the inline request dock drawer for app-owned child threads inside HostProvider", async () => {
    const world = demoWorld();
    const childKey = Object.keys(world.threads).find((id) =>
      world.threads[id]?.lines.some((line) => line.type === "request.opened"),
    );
    expect(childKey).toBeDefined();
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: "available",
      activity: "Waiting for approval",
      finalResponse: null,
    }));
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
    };
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(AgentDetail, {
            agent: makeNativeAgent({
              origin: "app_owned",
              childThreadId: childKey!,
              canOpenDetail: true,
            }),
            visible: true,
            loadDetail,
            onBack: vi.fn(),
            onOpenThread: vi.fn(),
            sendMessage: vi.fn(async () => {}),
          }),
        }),
      );
    });
    await vi.waitFor(() => {
      expect(container.querySelector("[data-child-inline-dock]")).not.toBeNull();
    });
  });
});
