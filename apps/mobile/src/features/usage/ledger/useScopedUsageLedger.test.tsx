// @vitest-environment jsdom
import type { Goat2ScopedUsageLedgerResult, Goat2UsageLedgerTarget } from "@goat2/client-runtime/goat2/usage-ledger";
import { EnvironmentId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";

import { reporting, scopedLedger, snapshotOf } from "./ledgerFixtures.test-support";
import { useScopedUsageLedger, type ScopedUsageLedgerHost, type ScopedUsageLedgerState } from "./useScopedUsageLedger";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const OLD = { environmentId: EnvironmentId.make("env-old"), label: "Old host" };
const NEW = { environmentId: EnvironmentId.make("env-new"), label: "New host" };
const ready = (tag: string): Goat2ScopedUsageLedgerResult => ({
  status: "ready",
  ledger: scopedLedger(snapshotOf({ today: "2026-12-11", days: [] }), [reporting(tag, tag, 1, 0)]),
});

let calls: Array<{
  readonly environmentId: string;
  readonly target: Goat2UsageLedgerTarget;
  readonly refresh: boolean;
  readonly done: ReturnType<typeof deferred<Goat2ScopedUsageLedgerResult>>;
}>;
let state: ScopedUsageLedgerState | null;
const read = (environmentId: string, input: { target: Goat2UsageLedgerTarget; refresh?: boolean }) => {
  const done = deferred<Goat2ScopedUsageLedgerResult>();
  calls.push({ environmentId, target: input.target, refresh: input.refresh === true, done });
  return done.promise;
};

function Probe(props: { readonly hosts: readonly ScopedUsageLedgerHost[]; readonly target: Goat2UsageLedgerTarget | null }) {
  state = useScopedUsageLedger(read, props.hosts, props.target);
  return null;
}

describe("useScopedUsageLedger", () => {
  let root: ReturnType<typeof createRoot>;
  beforeEach(() => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    calls = [];
    state = null;
    root = createRoot(document.createElement("div"));
  });
  afterEach(() => {
    act(() => root.unmount());
  });

  it("is local and reads nothing while the connected-machines view applies", () => {
    act(() => root.render(<Probe hosts={[NEW]} target={null} />));
    expect(state?.status).toBe("local");
    expect(calls).toEqual([]);
  });

  it("skips a host on an older build and reads the fleet through the next one", async () => {
    act(() => root.render(<Probe hosts={[OLD, NEW]} target={{ fleet: true }} />));
    expect(state?.status).toBe("loading");
    expect(calls.map((call) => call.environmentId)).toEqual(["env-old"]);
    await act(async () => calls[0]!.done.resolve({ status: "unsupported" }));
    expect(calls.map((call) => call.environmentId)).toEqual(["env-old", "env-new"]);
    await act(async () => calls[1]!.done.resolve(ready("studio")));
    expect(state?.status).toBe("ready");
    expect(state?.via?.label).toBe("New host");
    expect(state?.machines.map((entry) => entry.machine.nodeId)).toEqual(["studio"]);
  });

  it("is unsupported when no connected host can read other machines", async () => {
    act(() => root.render(<Probe hosts={[OLD]} target={{ fleet: true }} />));
    await act(async () => calls[0]!.done.resolve({ status: "unsupported" }));
    expect(state?.status).toBe("unsupported");
    expect(state?.via?.label).toBe("Old host");
  });

  it("keeps the last answer during a refresh and never lets an older read overwrite a newer one", async () => {
    act(() => root.render(<Probe hosts={[NEW]} target={{ fleet: true }} />));
    const first = calls[0]!;
    let refreshing: Promise<void> | undefined;
    act(() => {
      refreshing = state?.refresh();
    });
    expect(calls[1]?.refresh).toBe(true);
    await act(async () => calls[1]!.done.resolve(ready("fresh")));
    await act(async () => refreshing);
    await act(async () => first.done.resolve(ready("stale")));
    expect(state?.ledger?.scope.machines[0]?.machine.nodeId).toBe("fresh");
    expect(state?.refreshing).toBe(false);
  });

  it("reads each selection afresh and never shows a target's earlier answer as current", async () => {
    const machine = { machine: { nodeId: "mini", name: "Mini" } };
    act(() => root.render(<Probe hosts={[NEW]} target={{ fleet: true }} />));
    await act(async () => calls[0]!.done.resolve(ready("studio")));
    act(() => root.render(<Probe hosts={[NEW]} target={machine} />));
    expect(calls[1]?.target).toEqual(machine);
    await act(async () => calls[1]!.done.resolve({ status: "failed" }));
    expect(state?.status).toBe("failed");
    expect(state?.machines.map((entry) => entry.machine.nodeId)).toEqual(["studio"]);
    act(() => root.render(<Probe hosts={[NEW]} target={{ fleet: true }} />));
    // Back on All machines: a fresh read, and loading until it answers (a machine may have gone offline since).
    expect(calls).toHaveLength(3);
    expect(state?.status).toBe("loading");
    expect(state?.ledger).toBeNull();
    await act(async () => calls[2]!.done.resolve(ready("studio-now")));
    expect(state?.ledger?.scope.machines[0]?.machine.nodeId).toBe("studio-now");
  });
});
