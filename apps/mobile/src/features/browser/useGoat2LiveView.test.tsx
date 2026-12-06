// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat/contracts";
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
  atomCounter: 0,
  createdAtoms: [] as Array<{ readonly id: number }>,
  reset() {
    this.listeners.clear();
    this.values.clear();
    this.takeCmd.mockReset();
    this.releaseCmd.mockReset();
    this.inputCmd.mockReset();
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

vi.mock("@goat/client-runtime/state/runtime", () => ({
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
    return mocks.inputCmd;
  },
}));

import { useGoat2LiveView, type UseGoat2LiveViewResult } from "./useGoat2LiveView";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("useGoat2LiveView disconnect and releaseControl error handling (R3B-P1-2)", () => {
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
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    // Atom 0 = framesAtom, Atom 1 = controlAtom.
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

    // Disconnect emits null on controlAtom -> control must clear immediately.
    act(() => {
      mocks.emit(controlAtom, AsyncResult.success(null));
    });
    expect(observed.value?.control).toBeNull();

    act(() => root.unmount());
  });

  it("surfaces errorMessage and retains control state when releaseControl fails", async () => {
    mocks.takeCmd.mockResolvedValue(
      AsyncResult.success({
        threadId: "thr-1",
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
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: "tab-1",
        enabled: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    await act(async () => {
      await observed.value?.takeControl();
    });
    expect(observed.value?.control?.controller).toBe("you");

    await act(async () => {
      await observed.value?.releaseControl();
    });

    expect(observed.value?.control?.controller).toBe("you");
    expect(observed.value?.errorMessage).toBe("Host still holds control lock");

    act(() => root.unmount());
  });

  it("resets stale frame, control, and errorMessage immediately when switching tabId (R4B-P1-1)", async () => {
    mocks.releaseCmd.mockResolvedValue(AsyncResult.success(null));
    const observed: { value: UseGoat2LiveViewResult | null } = { value: null };
    function Probe(props: { readonly tabId: string }) {
      observed.value = useGoat2LiveView({
        environmentId: EnvironmentId.make("env-1"),
        threadId: ThreadId.make("thr-1"),
        surface: "browser",
        tabId: props.tabId,
        enabled: true,
      });
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe tabId="tab-a" />);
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

    // Switching to tab-b creates new Initial atoms -> Tab A's frame and control must clear immediately.
    act(() => {
      root.render(<Probe tabId="tab-b" />);
    });
    expect(observed.value?.frame).toBeNull();
    expect(observed.value?.control).toBeNull();
    expect(observed.value?.errorMessage).toBeNull();
    expect(mocks.releaseCmd).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { threadId: "thr-1", surface: "browser", tabId: "tab-a" },
    });

    act(() => root.unmount());
  });
});
