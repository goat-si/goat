// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { useDefaultAccounts } from "../providers/accountView.ts";
import { MAX_RECONCILE_ENTRIES, markProviderSignInStarted } from "../providers/providerSignInReconcile.ts";
import { useCheckpointPlanServed } from "./checkpointPlanRestore.ts";
import { useCheckpointRollbackStore } from "./checkpointRollback.ts";
import { MAX_CHECKPOINT_THREADS } from "./checkpointThreadLimit.ts";
import { installReviewHost } from "./review.ts";
import { setGoat2RefsClient } from "./vcsOps.ts";
import {
  MAX_IDLE_THREAD_TERMINAL_REGISTRIES,
  threadTerminals,
} from "./threadTerminals.ts";
import {
  createTerminalRuntimeStore,
  MAX_TERMINAL_RUNTIME_ENTRIES,
  TERMINAL_ACTIVITY_EMIT_INTERVAL_MS,
  TERMINAL_TAIL_CHARS,
} from "../terminal/terminalRuntime.ts";
import {
  MAX_FOCUSED_AT_ENTRIES,
  registerTerminalSurface,
  terminalLastFocusedAt,
  type TerminalSurfaceHandle,
} from "../terminal/terminalSurfaces.ts";
import {
  MAX_RUN_ERRORS,
  projectScriptRunErrors,
  setProjectScriptRunError,
} from "../terminal/projectScriptRun.ts";
import { colorOf } from "../terminal/ghostty/plainCells.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function createManualHost(initialCards: ReadonlyArray<ThreadCard> = []) {
  const frameListeners = new Set<(frame: HostFrame) => void>();
  const stateListeners = new Set<(state: ConnectionState) => void>();
  let state: ConnectionState = "open";
  const transport: Transport = {
    get state() { return state; },
    send() {},
    close() {
      state = "closed";
      for (const cb of stateListeners) cb(state);
    },
    onState(cb) { stateListeners.add(cb); return () => stateListeners.delete(cb); },
    onFrame(cb) { frameListeners.add(cb); return () => frameListeners.delete(cb); },
  };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: {
      load: () => ({
        cards: Object.fromEntries(initialCards.map((c) => [c.id, c])),
        bots: {},
      }),
      save: () => {},
    },
    demo: null,
  });
  const emit = (frame: HostFrame) => { for (const cb of frameListeners) cb(frame); };
  const setConn = (next: ConnectionState) => {
    state = next;
    for (const cb of stateListeners) cb(next);
  };
  return { client, emit, setConn };
}

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  setGoat2RefsClient(null);
  useCheckpointRollbackStore.getState().resetForTests();
  vi.useRealTimers();
});

describe("renderer V8 GC, fan-out isolation, and bounded cache guards", () => {
  it("does not wake accountView, checkpointPlanServed, review, vcsOps, or threadTerminals on text_append streaming", () => {
    const { client, emit } = createManualHost();
    const unwatch = client.watchThread("t-stream");
    const subId = client.getSnapshot().state.threads["t-stream"]?.subId;
    expect(subId).toBeTruthy();

    const accountRenders = vi.fn();
    const checkpointRenders = vi.fn();
    function Probe() {
      accountRenders(useDefaultAccounts());
      checkpointRenders(useCheckpointPlanServed(client, "t-stream"));
      return null;
    }

    const container = document.createElement("div");
    root = createRoot(container);
    act(() => {
      root?.render(
        <HostProvider value={{ client } as unknown as HostContextValue}>
          <Probe />
        </HostProvider>,
      );
    });

    const stopReview = installReviewHost(client);
    setGoat2RefsClient(client);
    const terms = threadTerminals(client, "t-stream");
    const stopTerms = terms.acquire();

    // Spy on client.subscribe vs client.subscribeConnection / watchHostStatus behavior by counting renders & getSnapshot reads.
    const accountBefore = accountRenders.mock.calls.length;
    const checkpointBefore = checkpointRenders.mock.calls.length;
    const subSpy = vi.spyOn(client, "getSnapshot");
    subSpy.mockClear();

    act(() => {
      for (let i = 0; i < 10; i += 1) {
        emit({
          type: "text_append",
          subId: subId!,
          threadId: "t-stream",
          itemId: "i1",
          offset: i * 5,
          text: "token",
        });
      }
    });

    expect(accountRenders).toHaveBeenCalledTimes(accountBefore);
    expect(checkpointRenders).toHaveBeenCalledTimes(checkpointBefore);
    // Neither installReviewHost, setGoat2RefsClient, nor threadTerminals called getSnapshot on streaming frames.
    expect(subSpy).toHaveBeenCalledTimes(0);

    stopTerms();
    stopReview();
    unwatch();
    client.close();
  });

  describe("terminalRuntime chunk ring, coalesced emits, LRU cap, and idle tail reclaim", () => {
    beforeEach(() => { vi.useFakeTimers(); });

    it("coalesces rapid lastActivityAt emits while preserving exact quiet prompt timing and bounded chunk-ring tail", () => {
      let clock = 10_000;
      const store = createTerminalRuntimeStore({
        now: () => clock,
        focusedAndVisible: () => false,
        storage: null,
      });
      const emits = vi.fn();
      store.subscribe(emits);
      const alerts: string[] = [];
      store.onNeedsYou((e) => alerts.push(e.reason));

      // First chunk transitions starting -> running and emits once.
      store.output("t1", "term1", "hello ", false);
      expect(emits).toHaveBeenCalledTimes(1);
      expect(store.get("t1", "term1").lastActivityAt).toBe(10_000);

      // 50 rapid chunks within TERMINAL_ACTIVITY_EMIT_INTERVAL_MS do NOT spam emit().
      for (let i = 0; i < 50; i += 1) {
        clock += 10;
        store.output("t1", "term1", `chunk-${i} `, false);
      }
      expect(emits).toHaveBeenCalledTimes(1);
      expect(store.get("t1", "term1").lastActivityAt).toBe(10_000);

      // After TERMINAL_ACTIVITY_EMIT_INTERVAL_MS elapses, next chunk updates lastActivityAt and emits once.
      clock += TERMINAL_ACTIVITY_EMIT_INTERVAL_MS;
      store.output("t1", "term1", "\nContinue? [y/N] ", false);
      expect(emits).toHaveBeenCalledTimes(2);
      expect(store.get("t1", "term1").lastActivityAt).toBe(clock);

      // Quiet prompt check uses exact lastOutputAt even if a chunk arrived inside the coalesce window.
      clock += 200;
      store.output("t1", "term1", "", false);
      clock += 3_000;
      vi.advanceTimersByTime(3_000);
      expect(alerts).toEqual(["waiting_input"]);

      // Chunk-ring tail stays capped at TERMINAL_TAIL_CHARS across many chunks.
      for (let i = 0; i < 40; i += 1) {
        store.output("t2", "term2", "x".repeat(1024), false);
      }
      store.output("t2", "term2", "TAIL_END", false);
      const tail = store.tail("t2", "term2");
      expect(tail.length).toBe(TERMINAL_TAIL_CHARS);
      expect(tail.endsWith("TAIL_END")).toBe(true);
    });

    it("caps retained terminal entries to MAX_TERMINAL_RUNTIME_ENTRIES (evicting exited first) and reclaims tails", () => {
      let clock = 1_000;
      const store = createTerminalRuntimeStore({
        now: () => clock,
        focusedAndVisible: () => false,
        storage: null,
      });
      for (let i = 0; i < MAX_TERMINAL_RUNTIME_ENTRIES + 15; i += 1) {
        clock += 10;
        store.output("t", `term-${i}`, `data-${i}`, false);
        if (i < 20) store.status("t", `term-${i}`, "exited", { exitCode: 0, signal: null });
      }
      expect(store.size()).toBe(MAX_TERMINAL_RUNTIME_ENTRIES);
      // Exited earliest entries were evicted before running ones.
      expect(store.tail("t", "term-0")).toBe("");
      expect(store.tail("t", `term-${MAX_TERMINAL_RUNTIME_ENTRIES + 14}`)).toBe(
        `data-${MAX_TERMINAL_RUNTIME_ENTRIES + 14}`,
      );

      // Mark one remaining entry exited; non-aggressive reclaim clears only exited tails, aggressive clears all.
      const lastId = `term-${MAX_TERMINAL_RUNTIME_ENTRIES + 14}`;
      const prevId = `term-${MAX_TERMINAL_RUNTIME_ENTRIES + 13}`;
      store.status("t", prevId, "exited", { exitCode: 0, signal: null });
      expect(store.reclaimIdleTails(false)).toBeGreaterThanOrEqual(1);
      expect(store.tail("t", prevId)).toBe("");
      expect(store.tail("t", lastId)).toBe(`data-${MAX_TERMINAL_RUNTIME_ENTRIES + 14}`);
      expect(store.reclaimIdleTails(true)).toBeGreaterThanOrEqual(1);
      expect(store.tail("t", lastId)).toBe("");
    });

    it("does not self-evict a newly created entry when all MAX_TERMINAL_RUNTIME_ENTRIES slots are running", () => {
      let clock = 1_000;
      const store = createTerminalRuntimeStore({
        now: () => clock,
        focusedAndVisible: () => false,
        storage: null,
      });
      const alerts: string[] = [];
      store.onNeedsYou((e) => alerts.push(`${e.terminalId}:${e.reason}`));

      for (let i = 0; i < MAX_TERMINAL_RUNTIME_ENTRIES; i += 1) {
        clock += 10;
        store.output("t", `run-${i}`, i === 0 ? "Continue? [y/N] " : `out-${i}`, false);
      }
      expect(store.size()).toBe(MAX_TERMINAL_RUNTIME_ENTRIES);

      // Adding a 129th terminal must evict oldest running ("run-0", clearing its quiet timer) and retain "run-new".
      clock += 10;
      store.output("t", "run-new", "fresh-output", false);
      expect(store.size()).toBe(MAX_TERMINAL_RUNTIME_ENTRIES);
      expect(store.tail("t", "run-new")).toBe("fresh-output");
      expect(store.get("t", "run-new").status).toBe("running");
      expect(store.tail("t", "run-0")).toBe("");

      // run-0's quiet timer must have been cleared on eviction so it never fires a ghost Needs-you alert.
      clock += 5_000;
      vi.advanceTimersByTime(5_000);
      expect(alerts).toEqual([]);
    });
  });

  it("caps terminalSurfaces focusedAt, projectScriptRun errors, threadTerminals idle registries, and checkpointRollback maps", async () => {
    // 1. terminalSurfaces focusedAt LRU cap (evicting unmounted surfaces first)
    const makeHandle = (): TerminalSurfaceHandle => {
      const element = document.createElement("div");
      return {
        element,
        isAtBottom: () => true,
        scrollToBottom: () => {},
        hasSelection: () => false,
        getSelection: () => "",
        sendInput: () => true,
        setInputBlocked: () => {},
        isBracketedPaste: () => false,
        confirmPaste: async () => "paste",
        focus: () => {},
        onOutput: () => () => {},
      };
    };
    const keepMounted = makeHandle();
    const unregisterKept = registerTerminalSurface("kept", "0", keepMounted);
    keepMounted.element.dispatchEvent(new Event("focusin", { bubbles: true }));
    for (let i = 0; i < MAX_FOCUSED_AT_ENTRIES + 10; i += 1) {
      const handle = makeHandle();
      const unreg = registerTerminalSurface("ephemeral", `term-${i}`, handle);
      handle.element.dispatchEvent(new Event("focusin", { bubbles: true }));
      unreg();
    }
    expect(terminalLastFocusedAt("kept", "0")).toBeGreaterThan(0);
    expect(terminalLastFocusedAt("ephemeral", "term-0")).toBe(0);
    expect(terminalLastFocusedAt("ephemeral", `term-${MAX_FOCUSED_AT_ENTRIES + 9}`)).toBeGreaterThan(0);
    unregisterKept();

    // 2. projectScriptRunErrors LRU cap
    for (let i = 0; i < MAX_RUN_ERRORS + 10; i += 1) {
      setProjectScriptRunError(`t-err-${i}`, `failed-${i}`);
    }
    expect(projectScriptRunErrors.get("t-err-0")).toBeNull();
    expect(projectScriptRunErrors.get(`t-err-${MAX_RUN_ERRORS + 9}`)).toBe(`failed-${MAX_RUN_ERRORS + 9}`);
    for (let i = 0; i < MAX_RUN_ERRORS + 10; i += 1) {
      setProjectScriptRunError(`t-err-${i}`, null);
    }

    // 3. threadTerminals idle registry LRU cap + idle reclaimer
    const { client } = createManualHost();
    const first = threadTerminals(client, "tt-0");
    const held = threadTerminals(client, "tt-held");
    const releaseHeld = held.acquire();
    for (let i = 1; i <= MAX_IDLE_THREAD_TERMINAL_REGISTRIES + 10; i += 1) {
      threadTerminals(client, `tt-${i}`);
    }
    // Oldest idle registry was evicted (new instance created on re-lookup); held registry stayed intact.
    expect(threadTerminals(client, "tt-held")).toBe(held);
    expect(threadTerminals(client, "tt-0")).not.toBe(first);
    const recent = threadTerminals(client, `tt-${MAX_IDLE_THREAD_TERMINAL_REGISTRIES + 10}`);
    noteIdleReclaimCandidate("memory-watchdog");
    expect(threadTerminals(client, `tt-${MAX_IDLE_THREAD_TERMINAL_REGISTRIES + 10}`)).not.toBe(recent);
    releaseHeld();
    client.close();

    // 4. checkpointRollback revertingByThread & undoByThread stay bounded at MAX_CHECKPOINT_THREADS
    const store = useCheckpointRollbackStore.getState();
    for (let i = 0; i < MAX_CHECKPOINT_THREADS + 20; i += 1) {
      store.setReverting(`cb-${i}`, true);
      store.setReverting(`cb-${i}`, false);
      store.setUndoAvailable(`cb-${i}`, { label: `t-${i}`, runMarker: `m-${i}` });
    }
    const snap = useCheckpointRollbackStore.getState();
    expect(Object.keys(snap.revertingByThread).length).toBeLessThanOrEqual(MAX_CHECKPOINT_THREADS);
    expect(Object.keys(snap.undoByThread).length).toBeLessThanOrEqual(MAX_CHECKPOINT_THREADS);
    expect(snap.revertingByThread[`cb-${MAX_CHECKPOINT_THREADS + 19}`]).toBe(false);

    // 5. providerSignInReconcile bounds startedAt map without throwing across > MAX_RECONCILE_ENTRIES
    for (let i = 0; i < MAX_RECONCILE_ENTRIES + 20; i += 1) {
      markProviderSignInStarted(`inst-${i}`, 1_000_000 + i);
    }

    // 6. plainCells colorOf caches frozen GhosttyColor instances
    const c1 = colorOf(0x112233);
    const c2 = colorOf(0x112233);
    expect(c1).toBe(c2);
    expect(Object.isFrozen(c1)).toBe(true);
    expect(c1).toEqual({ r: 0x11, g: 0x22, b: 0x33 });
  });
});
