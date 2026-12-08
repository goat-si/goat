// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  listeners: new Set<() => void>(),
  snapshots: [] as unknown[],
  holds: [] as unknown[][],
}));
vi.mock("@goat/client-runtime/goat2/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.snapshots,
  subscribeMobileFleetSnapshots: (listener: () => void) => {
    mocks.listeners.add(listener);
    return () => void mocks.listeners.delete(listener);
  },
  holdMobileMachineInterest: (...args: unknown[]) => {
    mocks.holds.push(args);
    return () => {};
  },
}));

import { useRelayedThreadMachineInterest } from "./useRelayedThreadMachineInterest";

// The fleet publishes new snapshot objects on every frame it keeps (fleetInterest.ts publish): counters, busy state.
const publish = (name: string, counterSeq: number) => {
  mocks.snapshots = [
    {
      environmentId: "env-hub",
      localNodeId: "node-hub",
      machines: [
        { status: { machine: { nodeId: "node-hub", name: "mbp-hub" }, state: "online" }, work: { counters: { counterSeq } } },
        { status: { machine: { nodeId: "peer-c3", name }, state: "online" }, work: { counters: { counterSeq } } },
      ],
    },
  ];
  for (const listener of mocks.listeners) listener();
};

describe("useRelayedThreadMachineInterest", () => {
  it("re-renders the thread route only when the relayed machine's name changes, not on every fleet frame", async () => {
    publish("cc-03", 0);
    let renders = 0;
    function Route() {
      renders += 1;
      useRelayedThreadMachineInterest("env-hub" as never, "goat2-remote:peer-c3:t-remote");
      return null;
    }
    const root = createRoot(document.createElement("div"));
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    try {
      await act(async () => root.render(<Route />));
      const afterMount = renders;
      for (let seq = 1; seq <= 20; seq += 1) await act(async () => publish("cc-03", seq));
      expect(renders).toBe(afterMount);
      expect(mocks.holds).toEqual([["env-hub", { nodeId: "peer-c3", name: "cc-03" }, "visible", { open: true }]]);
      await act(async () => publish("cc-03-renamed", 21));
      expect(renders).toBe(afterMount + 1);
      expect(mocks.holds.at(-1)).toEqual(["env-hub", { nodeId: "peer-c3", name: "cc-03-renamed" }, "visible", { open: true }]);
    } finally {
      await act(async () => root.unmount());
    }
  });
});
