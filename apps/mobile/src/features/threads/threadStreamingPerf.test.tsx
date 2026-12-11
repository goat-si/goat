// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const gitStateHarness = vi.hoisted(() => ({
  queryTargets: [] as Array<unknown>,
  branchTargets: [] as Array<unknown>,
}));

vi.mock("../../state/queries", () => ({
  useBranches: (target: unknown) => {
    gitStateHarness.branchTargets.push(target);
    return { data: null };
  },
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (target: unknown) => {
    gitStateHarness.queryTargets.push(target);
    return { data: null, error: null, isPending: false };
  },
}));
vi.mock("../../state/sourceControl", () => ({
  sourceControlEnvironment: {
    discovery: (input: unknown) => ({ kind: "discovery", input }),
  },
}));
vi.mock("../../state/use-vcs-action-state", () => ({
  useVcsActionState: () => ({ currentLabel: null }),
}));
vi.mock("../../state/use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: {
      environmentId: EnvironmentId.make("env-1"),
      id: ThreadId.make("thread-1"),
    },
  }),
}));
vi.mock("../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: "/repo" }),
}));

import { useSelectedThreadGitState } from "../../state/use-selected-thread-git-state";
import type { ThreadFeedRow } from "./pending-thread-feed";
import {
  hasActiveStreamingFeedRow,
  shouldLoadThreadAuxiliaryQueries,
  STREAM_SETTLING_GUARD_MS,
  useStreamingSettlingGuard,
  type StreamingSettlingGuardState,
} from "./threadStreamingPerf";

afterEach(() => {
  vi.useRealTimers();
});

describe("threadStreamingPerf", () => {
  it("enforces the 600ms settling guard after streaming ends and absorbs rapid status flips", async () => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const phases: Array<StreamingSettlingGuardState["phase"]> = [];
    const observed: { latest: StreamingSettlingGuardState | null } = { latest: null };

    function Probe(props: { readonly streaming: boolean }) {
      const guard = useStreamingSettlingGuard(props.streaming);
      observed.latest = guard;
      phases.push(guard.phase);
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => root.render(<Probe streaming={false} />));
      expect(observed.latest?.phase).toBe("idle");
      expect(observed.latest?.isGuarded).toBe(false);

      // Start streaming -> immediate guarded streaming phase.
      await act(async () => root.render(<Probe streaming />));
      expect(observed.latest?.phase).toBe("streaming");
      expect(observed.latest?.isGuarded).toBe(true);

      // Stop streaming -> enters 600ms settling guard instead of flipping immediately to idle.
      await act(async () => root.render(<Probe streaming={false} />));
      expect(observed.latest?.phase).toBe("settling");
      expect(observed.latest?.isSettling).toBe(true);
      expect(observed.latest?.isGuarded).toBe(true);

      // 599ms later: still guarded.
      await act(async () => {
        vi.advanceTimersByTime(STREAM_SETTLING_GUARD_MS - 1);
      });
      expect(observed.latest?.phase).toBe("settling");

      // Rapid flip back to streaming within 600ms: cancels settle timer and never hits idle.
      await act(async () => root.render(<Probe streaming />));
      expect(observed.latest?.phase).toBe("streaming");

      // Stop again and wait the full 600ms -> transitions cleanly to idle.
      await act(async () => root.render(<Probe streaming={false} />));
      expect(observed.latest?.phase).toBe("settling");
      await act(async () => {
        vi.advanceTimersByTime(STREAM_SETTLING_GUARD_MS);
      });
      expect(observed.latest?.phase).toBe("idle");
      expect(observed.latest?.isGuarded).toBe(false);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("gates auxiliary thread RPCs until detail or pending creation is ready (no pre-detail RPC storm)", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    expect(shouldLoadThreadAuxiliaryQueries({ hasDetail: false, hasPendingCreation: false })).toBe(
      false,
    );
    expect(shouldLoadThreadAuxiliaryQueries({ hasDetail: true, hasPendingCreation: false })).toBe(
      true,
    );
    expect(shouldLoadThreadAuxiliaryQueries({ hasDetail: false, hasPendingCreation: true })).toBe(
      true,
    );

    gitStateHarness.queryTargets = [];
    gitStateHarness.branchTargets = [];

    function GitProbe(props: { readonly enabled: boolean }) {
      useSelectedThreadGitState({ enabled: props.enabled });
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      // Pre-detail mount: zero discovery or branch queries fired.
      await act(async () => root.render(<GitProbe enabled={false} />));
      expect(gitStateHarness.queryTargets).toEqual([null]);
      expect(gitStateHarness.branchTargets).toEqual([
        { environmentId: null, cwd: null, query: null },
      ]);

      // Once detail arrives: auxiliary queries activate.
      gitStateHarness.queryTargets = [];
      gitStateHarness.branchTargets = [];
      await act(async () => root.render(<GitProbe enabled />));
      expect(gitStateHarness.queryTargets[0]).toMatchObject({ kind: "discovery" });
      expect(gitStateHarness.branchTargets[0]).toMatchObject({
        environmentId: EnvironmentId.make("env-1"),
        cwd: "/repo",
      });
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("detects active streaming assistant rows in the feed", () => {
    const settled = [
      { type: "message", id: "m1", message: { role: "assistant", streaming: false } },
    ] as unknown as ReadonlyArray<ThreadFeedRow>;
    const active = [
      ...settled,
      { type: "message", id: "m2", message: { role: "assistant", streaming: true } },
    ] as unknown as ReadonlyArray<ThreadFeedRow>;
    expect(hasActiveStreamingFeedRow(settled)).toBe(false);
    expect(hasActiveStreamingFeedRow(active)).toBe(true);
  });
});
