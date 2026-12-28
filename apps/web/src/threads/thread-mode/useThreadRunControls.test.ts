// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EngineDriver, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { blankCard } from "../../host/fakeHost.ts";
import { clearComposerStopStateForTests } from "../usePersistentComposerStop.ts";
import type { ThreadColumnRun } from "./threadColumnHelpers.ts";
import { useThreadRunControls } from "./useThreadRunControls.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-29T00:00:00.000Z";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  clearComposerStopStateForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearComposerStopStateForTests();
  vi.restoreAllMocks();
});

function makeRunningStopCard(driver: EngineDriver, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard("t-stop", "user", "Stop test", AT, {
      botId: null,
      parent: null,
      model: "gpt-6-astra",
      cwd: "/tmp/repo",
    }),
    status: "running",
    activeRunId: "run-1",
    engineRef: { driver, id: "sess-1" },
    runStop: {
      runId: "run-1",
      requestedAt: AT,
      unresponsiveAt: AT,
      background: false,
    },
    ...patch,
  };
}

describe("useThreadRunControls capability-driven forceStopSupported", () => {
  it("enables forceStopSupported for local owned processes, disables for cloud tasks and external OpenCode, and dispatches force_stop", async () => {
    const run = vi.fn<ThreadColumnRun>(async () => ({
      type: "command_result",
      reqId: "req-1",
      ok: true,
    }));
    const mounted = { current: true };
    const setError = vi.fn();

    let latest!: ReturnType<typeof useThreadRunControls>;
    function Harness(props: {
      readonly card: ThreadCard;
      readonly providerEntry?: ServerProviderEntry | null;
    }) {
      latest = useThreadRunControls({
        card: props.card,
        viewId: props.card.id,
        activeRunId: props.card.activeRunId ?? null,
        running: true,
        fenced: false,
        run,
        mounted,
        setError,
        effectiveCards: { [props.card.id]: props.card },
        remoteMoreCommands: false,
        providerEntry: props.providerEntry ?? null,
      });
      return null;
    }

    // 1. Local Codex thread -> forceStopSupported: true, cloud: false, handleForceStop wired
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard("codex"),
          providerEntry: {
            instanceId: "codex",
            driver: "codex",
            capabilities: { sessions: { executionLocation: "local", ownsProcess: true } },
          } as unknown as ServerProviderEntry,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(true);
    expect(latest.activeRunStop?.cloud).toBe(false);
    expect(latest.handleForceStop).toBeTypeOf("function");

    await act(async () => {
      await latest.handleForceStop?.();
    });
    expect(run).toHaveBeenCalledWith({
      type: "orchestration_change",
      request: {
        op: "force_stop",
        input: { threadId: "t-stop", runId: "run-1", reason: "Force stop" },
      },
    });

    // 2. Cloud task -> forceStopSupported: false, cloud: true, no handleForceStop
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard("codex"),
          providerEntry: {
            instanceId: "devinCloud",
            driver: "devinCloud",
            capabilities: { sessions: { executionLocation: "cloud" } },
          } as unknown as ServerProviderEntry,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(false);
    expect(latest.activeRunStop?.cloud).toBe(true);
    expect(latest.handleForceStop).toBeUndefined();

    // 3. External OpenCode (ownsProcess false) -> forceStopSupported: false
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard("opencode"),
          providerEntry: {
            instanceId: "opencode",
            driver: "opencode",
            capabilities: { sessions: { executionLocation: "local", ownsProcess: false } },
          } as unknown as ServerProviderEntry,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(false);
    expect(latest.activeRunStop?.cloud).toBe(false);
    expect(latest.handleForceStop).toBeUndefined();

    // 4. Managed OpenCode (ownsProcess: true) -> forceStopSupported: true
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard("opencode"),
          providerEntry: {
            instanceId: "opencode",
            driver: "opencode",
            capabilities: { sessions: { executionLocation: "local", ownsProcess: true } },
          } as unknown as ServerProviderEntry,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(true);
    expect(latest.activeRunStop?.cloud).toBe(false);
    expect(latest.handleForceStop).toBeTypeOf("function");

    // 5. ACP registry driver -> forceStopSupported: true, cloud: false
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard({ acpRegistry: { agentId: "goose" } }),
          providerEntry: null,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(true);
    expect(latest.activeRunStop?.cloud).toBe(false);

    // 6. Remote machine thread -> no local handleForceStop
    act(() =>
      root.render(
        createElement(Harness, {
          card: makeRunningStopCard("codex", { machine: { nodeId: "peer-1", name: "Peer" } }),
          providerEntry: {
            instanceId: "codex",
            driver: "codex",
            capabilities: { sessions: { executionLocation: "local", ownsProcess: true } },
          } as unknown as ServerProviderEntry,
        }),
      ),
    );
    expect(latest.activeRunStop?.forceStopSupported).toBe(true);
    expect(latest.handleForceStop).toBeUndefined();
  });
});
