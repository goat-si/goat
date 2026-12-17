// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

type AtomListener = (result: AsyncResult.AsyncResult<unknown, unknown>) => void;

const mocks = vi.hoisted(() => ({
  listeners: new Map<unknown, Set<AtomListener>>(),
  values: new Map<unknown, AsyncResult.AsyncResult<unknown, unknown>>(),
  takeCmd: vi.fn(),
  releaseCmd: vi.fn(),
  inputCmd: vi.fn(),
  navigateCmd: vi.fn(),
  atomCounter: 0,
  createdAtoms: [] as Array<{ readonly id: number }>,
  reset() {
    this.listeners.clear();
    this.values.clear();
    this.takeCmd.mockReset();
    this.releaseCmd.mockReset();
    this.inputCmd.mockReset();
    this.navigateCmd.mockReset();
    this.atomCounter = 0;
    this.createdAtoms = [];
  },
  emit(atom: unknown, value: AsyncResult.AsyncResult<unknown, unknown>) {
    this.values.set(atom, value);
    for (const listener of this.listeners.get(atom) ?? []) {
      listener(value);
    }
  },
}));

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: { readonly label: string }) => ({
    label: spec.label,
  }),
}));

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {
    atom: () => {
      const atom = { id: ++mocks.atomCounter };
      mocks.createdAtoms.push(atom);
      return atom;
    },
  },
}));

vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {
    get: (atom: unknown) => mocks.values.get(atom) ?? AsyncResult.initial(),
    subscribe: (atom: unknown, listener: AtomListener) => {
      let set = mocks.listeners.get(atom);
      if (!set) {
        set = new Set();
        mocks.listeners.set(atom, set);
      }
      set.add(listener);
      return () => {
        set.delete(listener);
      };
    },
  },
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: { readonly label?: string }) => {
    if (cmd.label === "take live view control") return mocks.takeCmd;
    if (cmd.label === "release live view control") return mocks.releaseCmd;
    if (cmd.label === "open address in live view") return mocks.navigateCmd;
    return mocks.inputCmd;
  },
}));

import { useGoat2LiveView, type UseGoat2LiveViewResult } from "./useGoat2LiveView";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("useGoat2LiveView disconnect, releaseControl, race-safety, and scope gating (R3B-P1-2 / P3-18)", () => {
  beforeEach(() => {
    mocks.reset();
  });

  it("clears control state when the control subscription emits null on session disconnect", async () => {
    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe() {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    const controlAtom = mocks.createdAtoms[1];
    expect(controlAtom).toBeDefined();

    act(() => {
      mocks.emit(
        controlAtom,
        AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-1",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
    });
    expect(observed.value?.control?.controller).toBe("you");

    act(() => {
      mocks.emit(controlAtom, AsyncResult.success(null));
    });
    expect(observed.value?.control).toBeNull();

    act(() => root.unmount());
  });

  it("surfaces errorMessage, returns structured failure, and retains control state when releaseControl fails", async () => {
    mocks.takeCmd.mockResolvedValue(
      AsyncResult.success({
        threadId: "thr-release-fail",
        surface: "browser",
        tabId: "tab-1",
        controller: "you",
        canOperate: true,
        generation: 2,
      }),
    );
    mocks.releaseCmd.mockResolvedValue(
      AsyncResult.failure(Cause.fail(new Error("Host still holds control lock"))),
    );

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe() {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-release-fail"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    let takeOutcome: { readonly ok: boolean; readonly errorMessage?: string } | undefined;
    await act(async () => {
      takeOutcome = await observed.value?.takeControl();
    });
    expect(takeOutcome).toEqual({ ok: true });
    expect(observed.value?.control?.controller).toBe("you");

    let releaseOutcome: { readonly ok: boolean; readonly errorMessage?: string } | undefined;
    await act(async () => {
      releaseOutcome = await observed.value?.releaseControl();
    });

    expect(releaseOutcome).toEqual({ ok: false, errorMessage: "Host still holds control lock" });
    expect(observed.value?.control?.controller).toBe("you");
    expect(observed.value?.errorMessage).toBe("Host still holds control lock");

    // Simulate disconnect on teardown so no background retry timer lingers past this test.
    const controlAtom = mocks.createdAtoms[1];
    act(() => mocks.emit(controlAtom, AsyncResult.success(null)));
    act(() => root.unmount());
  });

  it("synchronously wipes frame, control, and errorMessage on the first render after tab switch or backgrounding (R4B-P1-1 / P3-18)", async () => {
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));
    const renderSnapshots: Array<{
      readonly tabId: string;
      readonly enabled: boolean;
      readonly frameData: string | null;
      readonly controller: string | null;
    }> = [];
    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };

    function Probe(props: { readonly tabId: string; readonly enabled: boolean }) {
      const value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: props.tabId,
        enabled: props.enabled,
        canStream: true,
        canControl: true,
      });
      observed.value = value;
      renderSnapshots.push({
        tabId: props.tabId,
        enabled: props.enabled,
        frameData: value.frame?.data ?? null,
        controller: value.control?.controller ?? null,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe tabId="tab-a" enabled />);
    });

    const framesAtomA = mocks.createdAtoms[0];
    const controlAtomA = mocks.createdAtoms[1];
    act(() => {
      mocks.emit(
        framesAtomA,
        AsyncResult.success({
          type: "frame",
          seq: 1,
          width: 800,
          height: 600,
          viewportWidth: 800,
          viewportHeight: 600,
          mime: "image/jpeg",
          data: "TAB_A",
        }),
      );
      mocks.emit(
        controlAtomA,
        AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
    });
    expect(observed.value?.frame?.data).toBe("TAB_A");
    expect(observed.value?.control?.controller).toBe("you");

    // Switching to tab-b must wipe Tab A's pixels & control on the VERY FIRST render of tab-b (zero 1-frame flash).
    renderSnapshots.length = 0;
    act(() => {
      root.render(<Probe tabId="tab-b" enabled />);
    });
    expect(renderSnapshots[0]).toEqual({
      tabId: "tab-b",
      enabled: true,
      frameData: null,
      controller: null,
    });
    expect(observed.value?.frame).toBeNull();
    expect(observed.value?.control).toBeNull();
    expect(observed.value?.errorMessage).toBeNull();
    expect(mocks.releaseCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-1", surface: "browser", tabId: "tab-a" },
    });

    // Backgrounding (enabled: true -> false) wipes Tab B's pixels synchronously on the first render.
    const framesAtomB = mocks.createdAtoms[2];
    act(() => {
      mocks.emit(
        framesAtomB,
        AsyncResult.success({
          type: "frame",
          seq: 2,
          width: 800,
          height: 600,
          mime: "image/jpeg",
          data: "TAB_B",
        }),
      );
    });
    expect(observed.value?.frame?.data).toBe("TAB_B");

    renderSnapshots.length = 0;
    act(() => {
      root.render(<Probe tabId="tab-b" enabled={false} />);
    });
    expect(renderSnapshots[0]).toEqual({
      tabId: "tab-b",
      enabled: false,
      frameData: null,
      controller: null,
    });

    act(() => root.unmount());
  });

  it("auto-releases a late-settling takeControl lease after tab switch or unmount without leaking control onto the new tab", async () => {
    let resolveTake!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.takeCmd.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveTake = resolve;
        }),
    );
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string; readonly enabled: boolean }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: props.tabId,
        enabled: props.enabled,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe tabId="tab-a" enabled />);
    });

    // Start takeControl on tab-a, then switch to tab-b before takeControl resolves.
    let pendingTake!: Promise<{ readonly ok: boolean; readonly errorMessage?: string }>;
    act(() => {
      pendingTake = observed.value!.takeControl();
    });

    act(() => {
      root.render(<Probe tabId="tab-b" enabled />);
    });

    // Now the host finishes granting control for tab-a.
    await act(async () => {
      resolveTake(
        AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      await pendingTake;
    });

    // Stale grant must NOT attach to tab-b, and must immediately release tab-a's lease.
    expect(observed.value?.control).toBeNull();
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(1);
    expect(mocks.releaseCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-1", surface: "browser", tabId: "tab-a" },
    });

    act(() => root.unmount());
  });

  it("invalidates pending takeControl on canControl revocation or Stop and auto-releases the late grant", async () => {
    let resolveTake1!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    let resolveTake2!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.takeCmd
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveTake1 = resolve;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveTake2 = resolve;
          }),
      );
    mocks.releaseCmd
      .mockResolvedValueOnce(AsyncResult.success(null))
      .mockResolvedValueOnce(
        AsyncResult.failure(Cause.fail(new Error("Release failed after stop"))),
      );

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly canControl: boolean }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-revoke-stop"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
        canStream: true,
        canControl: props.canControl,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<Probe canControl />));

    // Case 1: canControl revoked mid-flight while takeControl is pending.
    let take1!: Promise<{ readonly ok: boolean; readonly errorMessage?: string }>;
    act(() => {
      take1 = observed.value!.takeControl();
    });
    act(() => root.render(<Probe canControl={false} />));
    await act(async () => {
      resolveTake1(
        AsyncResult.success({
          threadId: "thr-revoke-stop",
          surface: "browser",
          tabId: "tab-1",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      await take1;
    });
    expect(observed.value?.control).toBeNull();
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(1);

    // Case 2: cancelAndReleaseControl (Stop) invoked while takeControl is pending; late release failure is surfaced.
    act(() => root.render(<Probe canControl />));
    let take2!: Promise<{ readonly ok: boolean; readonly errorMessage?: string }>;
    let cancelOutcome!: Promise<{ readonly ok: boolean; readonly errorMessage?: string }>;
    act(() => {
      take2 = observed.value!.takeControl();
      cancelOutcome = observed.value!.cancelAndReleaseControl();
    });
    await act(async () => {
      resolveTake2(
        AsyncResult.success({
          threadId: "thr-revoke-stop",
          surface: "browser",
          tabId: "tab-1",
          controller: "you",
          canOperate: true,
          generation: 2,
        }),
      );
      await take2;
    });
    expect(observed.value?.control).toBeNull();
    expect(await cancelOutcome).toEqual({
      ok: false,
      errorMessage: "Release failed after stop",
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);

    // Simulate disconnect on teardown so no background retry timer lingers past this test.
    const controlAtom = mocks.createdAtoms[1];
    act(() => mocks.emit(controlAtom, AsyncResult.success(null)));
    act(() => root.unmount());
  });

  it("serializes A -> B -> A re-entry so stale take #1 auto-releases strictly BEFORE take #2 executes on tab A", async () => {
    const order: string[] = [];
    let resolveTake1!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    let resolveRelease1!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;

    mocks.takeCmd
      .mockImplementationOnce(() => {
        order.push("take#1:start");
        return new Promise((resolve) => {
          resolveTake1 = resolve;
        });
      })
      .mockImplementationOnce(async () => {
        order.push("take#2:start");
        return AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 2,
        });
      });
    mocks.releaseCmd.mockImplementationOnce(() => {
      order.push("release#1:start");
      return new Promise((resolve) => {
        resolveRelease1 = resolve;
      });
    });

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: props.tabId,
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<Probe tabId="tab-a" />));

    // Start take#1 on tab-a, switch to tab-b, then switch back to tab-a and start take#2.
    let p1!: Promise<{ readonly ok: boolean }>;
    let p2!: Promise<{ readonly ok: boolean }>;
    act(() => {
      p1 = observed.value!.takeControl();
    });
    act(() => root.render(<Probe tabId="tab-b" />));
    act(() => root.render(<Probe tabId="tab-a" />));
    act(() => {
      p2 = observed.value!.takeControl();
    });

    // take#2 must NOT have started yet while take#1 is still queued on tab-a.
    expect(order).toEqual(["take#1:start"]);

    // Settle take#1 -> triggers stale release#1 inside the same FIFO slot; take#2 STILL waits!
    await act(async () => {
      resolveTake1(
        AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(order).toEqual(["take#1:start", "release#1:start"]);

    // Now finish release#1 -> take#2 finally runs and acquires tab-a cleanly without being revoked!
    await act(async () => {
      resolveRelease1(AsyncResult.success(null));
      await Promise.all([p1, p2]);
    });
    expect(order).toEqual(["take#1:start", "release#1:start", "take#2:start"]);
    expect(observed.value?.control?.controller).toBe("you");
    expect(observed.value?.control?.generation).toBe(2);

    act(() => root.unmount());
  });

  it("blocks frame subscription and control/input commands when positive scope gates are false, and releases on revocation", async () => {
    mocks.takeCmd.mockResolvedValue(
      AsyncResult.success({
        threadId: "thr-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "you",
        canOperate: true,
        generation: 1,
      }),
    );
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly canStream: boolean; readonly canControl: boolean }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
        canStream: props.canStream,
        canControl: props.canControl,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe canStream={false} canControl={false} />);
    });

    // Only controlAtom is created when canStream is false (no preview frames subscription).
    expect(mocks.createdAtoms).toHaveLength(1);

    let outcome: { readonly ok: boolean; readonly errorMessage?: string } | undefined;
    await act(async () => {
      outcome = await observed.value?.takeControl();
      await observed.value?.sendInput({ type: "reload" });
    });
    expect(outcome?.ok).toBe(false);
    expect(mocks.takeCmd).not.toHaveBeenCalled();
    expect(mocks.inputCmd).not.toHaveBeenCalled();

    // Grant control, take lease, then revoke canControl -> must release immediately.
    act(() => {
      root.render(<Probe canStream canControl />);
    });
    await act(async () => {
      await observed.value?.takeControl();
    });
    expect(observed.value?.control?.controller).toBe("you");

    act(() => {
      root.render(<Probe canStream canControl={false} />);
    });
    expect(mocks.releaseCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-1", surface: "browser", tabId: "tab-1" },
    });

    act(() => root.unmount());
  });

  it("serializes null-tabId take with subsequent concrete tab-a take and releases the host-resolved tabId strictly first", async () => {
    const order: string[] = [];
    let resolveNullTake!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    let resolveNullRelease!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;

    mocks.takeCmd
      .mockImplementationOnce(() => {
        order.push("take#null:start");
        return new Promise((resolve) => {
          resolveNullTake = resolve;
        });
      })
      .mockImplementationOnce(async () => {
        order.push("take#tab-a:start");
        return AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 2,
        });
      });
    mocks.releaseCmd
      .mockImplementationOnce((req: { readonly input: { readonly tabId?: string } }) => {
        order.push(`release:${req.input.tabId ?? "unscoped"}`);
        return new Promise((resolve) => {
          resolveNullRelease = resolve;
        });
      })
      .mockResolvedValue(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string | null }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: props.tabId,
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<Probe tabId={null} />));

    // Before owner replay finishes, user taps Take control with tabId=null.
    let pNull!: Promise<{ readonly ok: boolean }>;
    let pTabA!: Promise<{ readonly ok: boolean }>;
    act(() => {
      pNull = observed.value!.takeControl();
    });

    // Owner replay selects tab-a and user takes control on tab-a before take#null settles.
    act(() => root.render(<Probe tabId="tab-a" />));
    act(() => {
      pTabA = observed.value!.takeControl();
    });
    expect(order).toEqual(["take#null:start"]);

    // take#null settles with concrete host-resolved tabId "tab-resolved" -> releases concrete tabId
    // strictly inside the thread+surface FIFO slot BEFORE take#tab-a starts.
    await act(async () => {
      resolveNullTake(
        AsyncResult.success({
          threadId: "thr-1",
          surface: "browser",
          tabId: "tab-resolved",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(order).toEqual(["take#null:start", "release:tab-resolved"]);

    await act(async () => {
      resolveNullRelease(AsyncResult.success(null));
      await Promise.all([pNull, pTabA]);
    });
    expect(order).toEqual(["take#null:start", "release:tab-resolved", "take#tab-a:start"]);
    expect(observed.value?.control?.tabId).toBe("tab-a");

    act(() => root.unmount());
  });

  it("preserves lease tracking and surfaces error when revocation release fails, then retries on cleanup", async () => {
    mocks.takeCmd.mockResolvedValueOnce(
      AsyncResult.success({
        threadId: "thr-1",
        surface: "browser",
        tabId: "tab-1",
        controller: "you",
        canOperate: true,
        generation: 1,
      }),
    );
    // 1st release (revocation) fails; 2nd release (cleanup attempt 1) fails; 3rd release (cleanup retry) succeeds.
    mocks.releaseCmd
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Revocation release failed"))))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Cleanup transient error"))))
      .mockResolvedValueOnce(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly canControl: boolean }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
        canStream: true,
        canControl: props.canControl,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<Probe canControl />));
    await act(async () => {
      await observed.value!.takeControl();
    });
    expect(observed.value?.control?.controller).toBe("you");

    // Revoking canControl attempts release; on failure, surfaces error AND retains activeLeaseRef.
    await act(async () => {
      root.render(<Probe canControl={false} />);
      await Promise.resolve();
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(1);
    expect(observed.value?.errorMessage).toBe("Revocation release failed");

    // Subsequent unmount cleanup still sees the held lease and retries once after transient failure.
    await act(async () => {
      root.unmount();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
  });

  it("persists failed stale take release across unmount/tab-switch and reconciles before allowing a new take", async () => {
    let resolveStaleTake!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.takeCmd
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveStaleTake = resolve;
          }),
      )
      .mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-stale-persist",
          surface: "browser",
          tabId: "tab-b",
          controller: "you",
          canOperate: true,
          generation: 2,
        }),
      );
    // 1st release (stale auto-release on unmount) fails; 2nd release (on remount) fails; 3rd release (before take on tab-b) succeeds.
    mocks.releaseCmd
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Stale release refused"))))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Still holding tab-a"))))
      .mockResolvedValueOnce(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-stale-persist"),
        surface: "browser",
        tabId: props.tabId,
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const c1 = document.createElement("div");
    const r1 = createRoot(c1);
    act(() => r1.render(<Probe tabId="tab-a" />));

    let staleTake!: Promise<{ readonly ok: boolean }>;
    act(() => {
      staleTake = observed.value!.takeControl();
    });
    // Unmount while takeControl is still in flight (e.g. surviving float keeps connection alive).
    act(() => r1.unmount());

    // Stale grant arrives and its first auto-release fails -> must persist in module-level registry.
    await act(async () => {
      resolveStaleTake(
        AsyncResult.success({
          threadId: "thr-stale-persist",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      await staleTake;
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(1);

    // Remount on tab-b -> immediately attempts reconciliation and surfaces failure; takeControl reconciles
    // tab-a cleanly BEFORE executing takeCmd on tab-b.
    const c2 = document.createElement("div");
    const r2 = createRoot(c2);
    await act(async () => {
      r2.render(<Probe tabId="tab-b" />);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);
    expect(observed.value?.errorMessage).toBe("Still holding tab-a");

    await act(async () => {
      const outcome = await observed.value!.takeControl();
      expect(outcome.ok).toBe(true);
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
    expect(mocks.releaseCmd).toHaveBeenLastCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-stale-persist", surface: "browser", tabId: "tab-a" },
    });
    expect(observed.value?.control?.tabId).toBe("tab-b");

    // Clean up tab-b lease on unmount.
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));
    act(() => r2.unmount());
  });

  it("blocks new takeControl after two failed cleanup releases on tab switch until the stranded lease reconciles", async () => {
    mocks.takeCmd
      .mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-cleanup-fail",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      )
      .mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-cleanup-fail",
          surface: "browser",
          tabId: "tab-b",
          controller: "you",
          canOperate: true,
          generation: 2,
        }),
      );
    // Cleanup attempt 1 + retry fail, then take-time reconcile attempt 3 fails (blocking take#2),
    // then attempt 4 succeeds and allows take#2.
    mocks.releaseCmd
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Cleanup 1 failed"))))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Cleanup 2 failed"))))
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Host still holds tab-a"))))
      .mockResolvedValueOnce(AsyncResult.success(null))
      .mockResolvedValue(AsyncResult.success(null));

    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-cleanup-fail"),
        surface: "browser",
        tabId: props.tabId,
        enabled: true,
        canStream: true,
        canControl: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(<Probe tabId="tab-a" />));
    await act(async () => {
      await observed.value!.takeControl();
    });
    expect(observed.value?.control?.tabId).toBe("tab-a");

    // Switch tab-a -> tab-b: both cleanup release attempts fail and persist tab-a as unresolved.
    await act(async () => {
      root.render(<Probe tabId="tab-b" />);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);

    // Attempting takeControl on tab-b while tab-a still refuses release MUST fail and NOT invoke takeCmd#2.
    await act(async () => {
      const blocked = await observed.value!.takeControl();
      expect(blocked).toEqual({ ok: false, errorMessage: "Host still holds tab-a" });
    });
    expect(mocks.takeCmd).toHaveBeenCalledTimes(1);
    expect(observed.value?.errorMessage).toBe("Host still holds tab-a");

    // Once reconciliation succeeds, takeControl on tab-b proceeds cleanly.
    await act(async () => {
      const allowed = await observed.value!.takeControl();
      expect(allowed).toEqual({ ok: true });
    });
    expect(mocks.takeCmd).toHaveBeenCalledTimes(2);
    expect(observed.value?.control?.tabId).toBe("tab-b");

    act(() => root.unmount());
  });

  it("auto-reconciles a failed release with bounded backoff while a surviving float keeps the connection open and no future mount or take occurs", async () => {
    vi.useFakeTimers();
    try {
      mocks.takeCmd.mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-bg-reconcile",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      // Cleanup attempt 1 + retry fail, background backoff attempt 1 (250ms) fails, attempt 2 (500ms) succeeds.
      mocks.releaseCmd
        .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Cleanup 1 failed"))))
        .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Cleanup 2 failed"))))
        .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Host still busy"))))
        .mockResolvedValueOnce(AsyncResult.success(null));

      const screenObserved: { value: UseGoat2LiveViewResult | null } = { value: null };
      const floatObserved: { value: UseGoat2LiveViewResult | null } = { value: null };

      function ScreenProbe() {
        screenObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make("thr-bg-reconcile"),
          surface: "browser",
          tabId: "tab-a",
          enabled: true,
          canStream: true,
          canControl: true,
        });
        return null;
      }

      function FloatProbe() {
        floatObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make("thr-bg-reconcile"),
          surface: "browser",
          tabId: null,
          enabled: true,
          canStream: true,
          canControl: false,
        });
        return null;
      }

      const floatRoot = createRoot(document.createElement("div"));
      const screenRoot = createRoot(document.createElement("div"));
      act(() => {
        floatRoot.render(<FloatProbe />);
        screenRoot.render(<ScreenProbe />);
      });

      await act(async () => {
        await screenObserved.value!.takeControl();
      });
      expect(screenObserved.value?.control?.tabId).toBe("tab-a");

      // User closes full-screen view while float remains mounted; NO remount or takeControl follows.
      await act(async () => {
        screenRoot.unmount();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);
      expect(floatObserved.value?.errorMessage).toBe("Cleanup 2 failed");

      // First backoff tick (250ms): retries automatically, still fails and updates passive error.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(250);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
      expect(floatObserved.value?.errorMessage).toBe("Host still busy");

      // Second backoff tick (+500ms): retries automatically, succeeds, and passively clears error.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(4);
      expect(mocks.releaseCmd).toHaveBeenLastCalledWith({
        environmentId: "env-1",
        input: { threadId: "thr-bg-reconcile", surface: "browser", tabId: "tab-a" },
      });
      expect(floatObserved.value?.errorMessage).toBeNull();

      // No further background retries fire after reconciliation succeeded.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_000);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(4);

      act(() => floatRoot.unmount());
    } finally {
      vi.useRealTimers();
    }
  });

  it("surfaces passive failure and auto-recovers when delayed tab-a cleanup finishes after tab-b effect already mounted", async () => {
    vi.useFakeTimers();
    try {
      mocks.takeCmd.mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-delayed-tab-cleanup",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      let resolveDelayedCleanup!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
      mocks.releaseCmd
        .mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              resolveDelayedCleanup = resolve;
            }),
        )
        .mockResolvedValueOnce(
          AsyncResult.failure(Cause.fail(new Error("Delayed cleanup failed"))),
        )
        .mockResolvedValueOnce(AsyncResult.success(null));

      const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
      function Probe(props: { readonly tabId: string }) {
        observed.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make("thr-delayed-tab-cleanup"),
          surface: "browser",
          tabId: props.tabId,
          enabled: true,
          canStream: true,
          canControl: true,
        });
        return null;
      }

      const root = createRoot(document.createElement("div"));
      act(() => root.render(<Probe tabId="tab-a" />));
      await act(async () => {
        await observed.value!.takeControl();
      });

      // Switch tab-a -> tab-b; tab-b's effect mounts BEFORE tab-a's cleanup release settles.
      act(() => root.render(<Probe tabId="tab-b" />));
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(1);
      expect(observed.value?.errorMessage).toBeNull();

      // Now tab-a's delayed cleanup settles with failure (and immediate retry also fails).
      // tab-b MUST passively surface the unresolved error WITHOUT any takeControl call.
      await act(async () => {
        resolveDelayedCleanup(
          AsyncResult.failure(Cause.fail(new Error("Delayed cleanup transient"))),
        );
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);
      expect(observed.value?.errorMessage).toBe("Delayed cleanup failed");

      // Background backoff tick (250ms) reconciles tab-a and passively clears tab-b's error.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(250);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
      expect(mocks.releaseCmd).toHaveBeenLastCalledWith({
        environmentId: "env-1",
        input: { threadId: "thr-delayed-tab-cleanup", surface: "browser", tabId: "tab-a" },
      });
      expect(observed.value?.errorMessage).toBeNull();

      act(() => root.unmount());
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps reconciling persistently past 12 consecutive failures while a surviving float stays open, and stops immediately on Goat2WireClosedError disconnect", async () => {
    vi.useFakeTimers();
    try {
      // Part 1: 15 consecutive background failures (2 cleanup + 13 backoff ticks) -> succeeds on 16th with ZERO user action.
      mocks.takeCmd.mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-persistent-backoff",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      for (let i = 0; i < 15; i += 1) {
        mocks.releaseCmd.mockResolvedValueOnce(
          AsyncResult.failure(Cause.fail(new Error(`Transient host failure #${i + 1}`))),
        );
      }
      mocks.releaseCmd.mockResolvedValueOnce(AsyncResult.success(null));

      const screenObserved: { value: UseGoat2LiveViewResult | null } = { value: null };
      const floatObserved: { value: UseGoat2LiveViewResult | null } = { value: null };
      function ScreenProbe(props: { readonly threadId: string }) {
        screenObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make(props.threadId),
          surface: "browser",
          tabId: "tab-a",
          enabled: true,
          canStream: true,
          canControl: true,
        });
        return null;
      }
      function FloatProbe(props: { readonly threadId: string }) {
        floatObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make(props.threadId),
          surface: "browser",
          tabId: null,
          enabled: true,
          canStream: true,
          canControl: false,
        });
        return null;
      }

      const floatRoot = createRoot(document.createElement("div"));
      const screenRoot = createRoot(document.createElement("div"));
      act(() => {
        floatRoot.render(<FloatProbe threadId="thr-persistent-backoff" />);
        screenRoot.render(<ScreenProbe threadId="thr-persistent-backoff" />);
      });
      await act(async () => {
        await screenObserved.value!.takeControl();
      });
      await act(async () => {
        screenRoot.unmount();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);

      // Advance through 13 failing backoff ticks (250+500+1000+2000+4000 + 8*5000 = 47,750ms) + 14th succeeding tick (+5000ms).
      await act(async () => {
        await vi.advanceTimersByTimeAsync(47_750);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(15);
      expect(floatObserved.value?.errorMessage).toBe("Transient host failure #15");

      // Must NOT have given up after 12 attempts: next 5s tick reconciles and clears error!
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(16);
      expect(floatObserved.value?.errorMessage).toBeNull();
      act(() => floatRoot.unmount());

      // Part 2: Structured Goat2WireClosedError disconnect stops background retries immediately.
      mocks.releaseCmd.mockClear();
      mocks.takeCmd.mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-disconnect-stop",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      mocks.releaseCmd
        .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Temporary error 1"))))
        .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Temporary error 2"))))
        .mockResolvedValueOnce(
          AsyncResult.failure(Cause.fail({ _tag: "Goat2WireClosedError", message: "Socket closed" })),
        );

      const s2 = createRoot(document.createElement("div"));
      const f2 = createRoot(document.createElement("div"));
      act(() => {
        f2.render(<FloatProbe threadId="thr-disconnect-stop" />);
        s2.render(<ScreenProbe threadId="thr-disconnect-stop" />);
      });
      await act(async () => {
        await screenObserved.value!.takeControl();
      });
      await act(async () => {
        s2.unmount();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);
      expect(floatObserved.value?.errorMessage).toBe("Temporary error 2");

      // Next backoff tick receives Goat2WireClosedError -> clears unresolved state and halts retries.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(250);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
      expect(floatObserved.value?.errorMessage).toBeNull();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
      act(() => f2.unmount());
    } finally {
      vi.useRealTimers();
    }
  });

  it("retains unresolved state and keeps retrying on structured not_available, remote_unsupported, and loose message text until host confirms release", async () => {
    vi.useFakeTimers();
    try {
      mocks.takeCmd.mockResolvedValueOnce(
        AsyncResult.success({
          threadId: "thr-fail-closed-errors",
          surface: "browser",
          tabId: "tab-a",
          controller: "you",
          canOperate: true,
          generation: 1,
        }),
      );
      mocks.releaseCmd
        .mockResolvedValueOnce(
          AsyncResult.failure(
            Cause.fail(Object.assign(new Error("Target busy"), { code: "not_available" })),
          ),
        )
        .mockResolvedValueOnce(
          AsyncResult.failure(
            Cause.fail(
              Object.assign(new Error("Remote route unavailable"), { code: "remote_unsupported" }),
            ),
          ),
        )
        .mockResolvedValueOnce(
          AsyncResult.failure(Cause.fail(new Error("Upstream peer not connected right now"))),
        )
        .mockResolvedValueOnce(AsyncResult.success(null));

      const screenObserved: { value: UseGoat2LiveViewResult | null } = { value: null };
      const floatObserved: { value: UseGoat2LiveViewResult | null } = { value: null };
      function ScreenProbe() {
        screenObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make("thr-fail-closed-errors"),
          surface: "browser",
          tabId: "tab-a",
          enabled: true,
          canStream: true,
          canControl: true,
        });
        return null;
      }
      function FloatProbe() {
        floatObserved.value = useGoat2LiveView({
          environmentId: EnvironmentId.make("env-1"),
          threadId: ThreadId.make("thr-fail-closed-errors"),
          surface: "browser",
          tabId: null,
          enabled: true,
          canStream: true,
          canControl: false,
        });
        return null;
      }

      const floatRoot = createRoot(document.createElement("div"));
      const screenRoot = createRoot(document.createElement("div"));
      act(() => {
        floatRoot.render(<FloatProbe />);
        screenRoot.render(<ScreenProbe />);
      });
      await act(async () => {
        await screenObserved.value!.takeControl();
      });

      // Unmount screen while float keeps connection open: cleanup attempt 1 (not_available)
      // and retry (remote_unsupported) MUST NOT clear the unresolved lease.
      await act(async () => {
        screenRoot.unmount();
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(2);
      expect(floatObserved.value?.errorMessage).toBe("Remote route unavailable");

      // Backoff tick 1 (250ms): plain Error containing "not connected" substring MUST NOT clear lease.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(250);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(3);
      expect(floatObserved.value?.errorMessage).toBe("Upstream peer not connected right now");

      // Backoff tick 2 (+500ms): host confirms release -> clears error and halts retries.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(mocks.releaseCmd).toHaveBeenCalledTimes(4);
      expect(floatObserved.value?.errorMessage).toBeNull();

      act(() => floatRoot.unmount());
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("useGoat2LiveView navigate (paired-phone address bar)", () => {
  beforeEach(() => {
    mocks.reset();
  });

  type Props = { readonly tabId: string; readonly canControl?: boolean; readonly surface?: "browser" | "desktop" };
  function mount(initial: Props) {
    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: Required<Props>) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-nav"),
        surface: props.surface,
        tabId: props.tabId,
        enabled: true,
        canStream: true,
        canControl: props.canControl,
      });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    const render = (next: Props) =>
      act(() => {
        root.render(<Probe tabId={next.tabId} canControl={next.canControl ?? true} surface={next.surface ?? "browser"} />);
      });
    render(initial);
    return { observed, render, root };
  }

  const control = (tabId: string) => ({
    threadId: "thr-nav",
    surface: "browser",
    tabId,
    controller: "you",
    canOperate: true,
    generation: 3,
  });

  async function inControl(tabId: string) {
    mocks.takeCmd.mockResolvedValue(AsyncResult.success(control(tabId)));
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));
    const view = mount({ tabId });
    await act(async () => {
      await view.observed.value!.takeControl();
    });
    return view;
  }

  it("opens an address under the held lease without taking control again or blocking Release", async () => {
    const { observed, root } = await inControl("tab-a");
    let resolveNavigate!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.navigateCmd.mockImplementation(() => new Promise((resolve) => (resolveNavigate = resolve)));
    let pending!: Promise<{ readonly ok: boolean; readonly openedTabId?: string }>;
    act(() => {
      pending = observed.value!.navigate("https://example.com/");
    });
    expect(mocks.navigateCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-nav", tabId: "tab-a", url: "https://example.com/" },
    });
    expect(mocks.takeCmd).toHaveBeenCalledTimes(1);
    // A slow page never holds up Give back.
    expect(observed.value?.busy).toBe(false);
    await act(async () => {
      await observed.value!.releaseControl();
    });
    expect(mocks.releaseCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-nav", surface: "browser", tabId: "tab-a" },
    });
    await act(async () => {
      resolveNavigate(AsyncResult.success(control("tab-a")));
      // Released meanwhile: the late answer is dropped.
      expect(await pending).toEqual({ ok: false });
    });
    act(() => root.unmount());
  });

  it("shows the host's refusal and sends nothing without control rights or on a desktop view", async () => {
    const view = await inControl("tab-a");
    mocks.navigateCmd.mockResolvedValue(
      AsyncResult.failure(Cause.fail(new Error("Another viewer currently controls this browser tab."))),
    );
    let outcome!: { readonly ok: boolean; readonly errorMessage?: string };
    await act(async () => {
      outcome = await view.observed.value!.navigate("https://example.com/");
    });
    expect(outcome).toEqual({ ok: false, errorMessage: "Another viewer currently controls this browser tab." });
    expect(view.observed.value?.errorMessage).toBe("Another viewer currently controls this browser tab.");
    act(() => view.root.unmount());

    mocks.navigateCmd.mockClear();
    for (const props of [{ tabId: "tab-a", canControl: false }, { tabId: "tab-a", surface: "desktop" as const }]) {
      const other = mount(props);
      await act(async () => {
        outcome = await other.observed.value!.navigate("https://example.com/");
      });
      expect(outcome.ok).toBe(false);
      act(() => other.root.unmount());
    }
    expect(mocks.navigateCmd).not.toHaveBeenCalled();
  });

  it("drops an answer for a tab the phone has moved away from", async () => {
    const { observed, render, root } = await inControl("tab-a");
    let resolveNavigate!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.navigateCmd.mockImplementation(() => new Promise((resolve) => (resolveNavigate = resolve)));
    let pending!: Promise<{ readonly ok: boolean }>;
    act(() => {
      pending = observed.value!.navigate("https://example.com/");
    });
    render({ tabId: "tab-b" });
    await act(async () => {
      resolveNavigate(AsyncResult.failure(Cause.fail(new Error("late"))));
      expect(await pending).toEqual({ ok: false });
    });
    expect(observed.value?.errorMessage).toBeNull();
    expect(observed.value?.control).toBeNull();
    act(() => root.unmount());
  });

  it("reports a fallback Open's new tab without claiming a lease the host did not grant", async () => {
    const { observed, root } = await inControl("tab-gone");
    mocks.navigateCmd.mockResolvedValue(AsyncResult.success({ ...control("tab-new"), controller: "agent" }));
    let outcome!: { readonly ok: boolean; readonly openedTabId?: string };
    await act(async () => {
      outcome = await observed.value!.navigate("https://example.com/");
    });
    expect(outcome).toEqual({ ok: true, openedTabId: "tab-new" });
    await act(async () => {
      await observed.value!.releaseControl();
    });
    expect(mocks.releaseCmd).toHaveBeenLastCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-nav", surface: "browser", tabId: "tab-gone" },
    });
    act(() => root.unmount());
  });

  it("drops a same-tab answer that arrives after Release", async () => {
    const { observed, root } = await inControl("tab-a");
    let resolveNavigate!: (value: AsyncResult.AsyncResult<unknown, unknown>) => void;
    mocks.navigateCmd.mockImplementation(() => new Promise((resolve) => (resolveNavigate = resolve)));
    let pending!: Promise<{ readonly ok: boolean }>;
    act(() => {
      pending = observed.value!.navigate("https://example.com/");
    });
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success({ ...control("tab-a"), controller: "agent", canOperate: false }));
    await act(async () => {
      await observed.value!.releaseControl();
    });
    expect(observed.value?.control?.controller).toBe("agent");
    await act(async () => {
      resolveNavigate(AsyncResult.success(control("tab-a")));
      expect(await pending).toEqual({ ok: false });
    });
    expect(observed.value?.control?.controller).toBe("agent");
    act(() => root.unmount());
  });
});
