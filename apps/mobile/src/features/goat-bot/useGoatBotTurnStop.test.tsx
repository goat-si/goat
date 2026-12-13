import { EnvironmentId } from "@goat2/contracts";
import { Cause } from "effect";
import { AsyncResult } from "effect/reactivity";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

import { useGoatBotTurnStop } from "./useGoatBotTurnStop";

type HookProps = Parameters<typeof useGoatBotTurnStop>[0];
type HookResult = ReturnType<typeof useGoatBotTurnStop>;

const ENV_A = EnvironmentId.make("env-a");
const ENV_B = EnvironmentId.make("env-b");

let unmount: (() => Promise<void>) | null = null;

afterEach(async () => {
  vi.useRealTimers();
  if (unmount) {
    await unmount();
    unmount = null;
  }
});

async function mountHook(initial: HookProps) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let latest!: HookResult;
  function Probe(props: { readonly input: HookProps }) {
    const value = useGoatBotTurnStop(props.input);
    useEffect(() => {
      latest = value;
    });
    latest = value;
    return null;
  }
  await act(async () => {
    root.render(<Probe input={initial} />);
  });
  unmount = async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  };
  return {
    current: () => latest,
    rerender: async (next: HookProps) => {
      await act(async () => {
        root.render(<Probe input={next} />);
      });
    },
  };
}

function runningShell(runId: string | null, status = "running") {
  return { runtime: { status, activeRunId: runId } };
}

it("hides Stop when the active run's provider turn already ended, but ignores stale turnEnded from older runs", async () => {
  const onStopTurn = vi.fn();
  const base: HookProps = {
    enabled: true,
    environmentId: ENV_A,
    threadId: "t-1",
    shell: runningShell("run-2"),
    activityRun: { runId: "run-1", turnEnded: true },
    mayStop: true,
    onStopTurn,
  };
  const h = await mountHook(base);
  // Stale turnEnded from run-1 must not hide Stop for run-2.
  expect(h.current().composer?.showStop).toBe(true);

  // Matching turnEnded for run-2 hides Stop.
  await h.rerender({
    ...base,
    activityRun: { runId: "run-2", turnEnded: true },
  });
  expect(h.current().composer?.showStop).toBe(false);

  // Queued without activeRunId cannot be interrupted.
  await h.rerender({
    ...base,
    shell: runningShell(null, "queued"),
    activityRun: null,
  });
  expect(h.current().composer?.showStop).toBe(false);
});

it("recovers immediately on synchronous throw or AsyncResult.failure and allows retry", async () => {
  const onStopTurn = vi
    .fn()
    .mockImplementationOnce(() => {
      throw new Error("sync boom");
    })
    .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("rpc failed"))))
    .mockResolvedValueOnce(AsyncResult.success(undefined));
  const h = await mountHook({
    enabled: true,
    environmentId: ENV_A,
    threadId: "t-1",
    shell: runningShell("run-1"),
    mayStop: true,
    onStopTurn,
  });

  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(onStopTurn).toHaveBeenCalledTimes(1);
  expect(h.current().composer?.pending).toBe(false);
  expect(h.current().composer?.disabled).toBe(false);

  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(onStopTurn).toHaveBeenCalledTimes(2);
  expect(h.current().composer?.pending).toBe(false);
  expect(h.current().composer?.disabled).toBe(false);

  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(onStopTurn).toHaveBeenCalledTimes(3);
  expect(h.current().composer?.pending).toBe(true);
  expect(h.current().composer?.disabled).toBe(true);
});

it("ignores delayed failure from a previous run or switched tab so the current pending stop stays locked", async () => {
  let rejectFirst!: (error: Error) => void;
  let resolveSecond!: (value: { ok: true }) => void;
  const onStopTurn = vi
    .fn()
    .mockImplementationOnce(
      () =>
        new Promise((_resolve, reject) => {
          rejectFirst = reject;
        }),
    )
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveSecond = resolve;
        }),
    );

  const firstProps: HookProps = {
    enabled: true,
    environmentId: ENV_A,
    threadId: "tab-1",
    shell: runningShell("run-1"),
    mayStop: true,
    onStopTurn,
  };
  const h = await mountHook(firstProps);
  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(h.current().composer?.pending).toBe(true);

  // Switch to another tab/thread with its own running turn and stop it.
  const secondProps: HookProps = {
    enabled: true,
    environmentId: ENV_B,
    threadId: "tab-2",
    shell: runningShell("run-2"),
    mayStop: true,
    onStopTurn,
  };
  await h.rerender(secondProps);
  expect(h.current().composer?.pending).toBe(false);
  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(h.current().composer?.pending).toBe(true);

  // Late rejection from tab-1 must NOT clear tab-2's pending stop.
  await act(async () => {
    rejectFirst(new Error("late failure"));
  });
  expect(h.current().composer?.pending).toBe(true);
  expect(h.current().composer?.disabled).toBe(true);

  await act(async () => {
    resolveSecond({ ok: true });
  });
});

it("re-enables after 10s timeout if the run never settles, and applies a 500ms replacementBlocked guard after settle", async () => {
  vi.useFakeTimers();
  const onStopTurn = vi.fn().mockResolvedValue({ ok: true });
  const runningProps: HookProps = {
    enabled: true,
    environmentId: ENV_A,
    threadId: "t-1",
    shell: runningShell("run-1"),
    mayStop: true,
    onStopTurn,
  };
  const h = await mountHook(runningProps);

  await act(async () => {
    h.current().composer?.onStop();
  });
  expect(h.current().composer?.pending).toBe(true);
  expect(h.current().composer?.disabled).toBe(true);

  // After 10s with no settle, Stop re-enables for retry.
  await act(async () => {
    vi.advanceTimersByTime(10_000);
  });
  expect(h.current().composer?.showStop).toBe(true);
  expect(h.current().composer?.pending).toBe(false);
  expect(h.current().composer?.disabled).toBe(false);

  // Retry succeeds and host settles -> enters 500ms replacementBlocked tap guard.
  await act(async () => {
    h.current().composer?.onStop();
  });
  await h.rerender({
    ...runningProps,
    shell: runningShell(null, "idle"),
  });
  expect(h.current().composer?.showStop).toBe(false);
  expect(h.current().composer?.replacementBlocked).toBe(true);

  await act(async () => {
    vi.advanceTimersByTime(500);
  });
  expect(h.current().composer?.replacementBlocked).toBe(false);
});
