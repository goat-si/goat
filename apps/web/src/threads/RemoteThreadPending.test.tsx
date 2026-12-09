// @vitest-environment jsdom
// Follow-up of #4464 (AUDIT-SAME-PEN-UNIFIED-UX): an open thread on machine A whose card has not arrived asks the host
// where it is (locate_thread). Two machines can hold copies of one id (review round 1 P1) and the host may answer from
// a cached lookup that never asked A (review round 2 P1), so only a key this app guessed (a child id opened from a
// thread on A) moves, and only when the answer shows A was asked; a key naming this machine itself opens here.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MachineRef, ThreadLocation } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { RemoteThreadPending } from "./ThreadMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THIS_MACHINE = { nodeId: "peer-here", name: "This Mac" };
const MACHINE_A = { nodeId: "peer-a", name: "Machine A" };
const MACHINE_B = { nodeId: "peer-b", name: "Machine B" };
const MACHINE_C = { nodeId: "peer-c", name: "Machine C" };
const FLEET = [THIS_MACHINE, MACHINE_A, MACHINE_B, MACHINE_C];

type LocateResult = Awaited<ReturnType<HostClient["locateThread"]>>;

let cleanup: (() => void) | null = null;
afterEach(() => cleanup?.());

/** The host's fleet feed: each machine listed, this one flagged local (fleet/localMachine.ts findLocalFleetMachine). */
function fleetOf(machines: ReadonlyArray<MachineRef>) {
  return {
    snapshot: { machines: machines.map((machine) => ({ status: { machine, state: "online" }, ...(machine === THIS_MACHINE ? { isLocal: true } : {}) })) },
    unavailable: null,
  };
}

function renderPending(machine: MachineRef, threadId: string, fleetMachines: ReadonlyArray<MachineRef> = FLEET, inferred = true) {
  let resolveLocate: (result: LocateResult) => void = () => {};
  const located = new Promise<LocateResult>((resolve) => { resolveLocate = resolve; });
  const asked: string[] = [];
  // The machine is linked (open) and the cards are settled, so the view asks the host at once.
  const openState = { status: "open", machine };
  const hostSnapshot = { connection: "open" };
  const feed = fleetOf(fleetMachines);
  const client = {
    setDocumentHidden: () => {},
    subscribe: () => () => {},
    getSnapshot: () => hostSnapshot,
    watchFleet: (cb: (value: unknown) => void) => { cb(feed); return () => {}; },
    holdMachineInterest: () => () => {},
    watchMachineOpenState: () => () => {},
    getMachineOpenState: () => openState,
    locateThread: (id: string) => { asked.push(id); return located; },
  } as unknown as HostClient;
  const redirects: string[] = [];
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
    cleanup = null;
  };
  act(() => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: createElement(RemoteThreadPending, { machine, threadId, settled: true, inferred, onRedirect: (key: string) => void redirects.push(key) }),
    }));
  });
  const reply = async (location: ThreadLocation) => {
    await act(async () => {
      resolveLocate({ ok: true, value: location });
      await located;
      await Promise.resolve();
    });
  };
  const status = () => container.querySelector("[data-remote-thread-pending]")?.textContent ?? null;
  return { asked, redirects, reply, status };
}

describe("RemoteThreadPending follows its own locate_thread answer only on proof", () => {
  it("opens a guessed key's thread on the other machine the answer names once machine A was asked and said no", async () => {
    const view = renderPending(MACHINE_A, "t-child");
    expect(view.asked).toEqual(["t-child"]);
    await view.reply({ threadId: "t-child", outcome: "remote", machine: MACHINE_B, unreachable: [MACHINE_C] });
    expect(view.redirects).toEqual([threadKey("t-child", MACHINE_B)]);
  });

  it("keeps a key a link or row named on its machine, even when the answer names another (it may be cached)", async () => {
    const view = renderPending(MACHINE_A, "t-named", FLEET, false);
    await view.reply({ threadId: "t-named", outcome: "remote", machine: MACHINE_B });
    expect(view.redirects).toEqual([]);
  });

  it("opens the thread here at once when the key names this machine itself (a scoped link pasted on its own machine)", () => {
    const view = renderPending(THIS_MACHINE, "t-here");
    // Once the fleet names this machine; a lookup sent before the fleet arrived is dropped.
    expect(view.redirects).toEqual(["t-here"]);
  });

  it("stays on machine A when the host answers local: it never asked A, which may hold its own copy of the id", async () => {
    const view = renderPending(MACHINE_A, "t-copy");
    await view.reply({ threadId: "t-copy", outcome: "local" });
    expect(view.redirects).toEqual([]);
  });

  it("stays on machine A when A could not be asked: unreachable, beyond the answer's cap, or not in this host's fleet", async () => {
    const unreachableA = renderPending(MACHINE_A, "t-1");
    await unreachableA.reply({ threadId: "t-1", outcome: "remote", machine: MACHINE_B, unreachable: [MACHINE_A] });
    expect(unreachableA.redirects).toEqual([]);
    cleanup?.();
    const capped = renderPending(MACHINE_A, "t-2");
    const sixteen = Array.from({ length: 16 }, (_, i) => ({ nodeId: "peer-x" + i, name: "X" + i }));
    await capped.reply({ threadId: "t-2", outcome: "remote", machine: MACHINE_B, unreachable: sixteen });
    expect(capped.redirects).toEqual([]);
    cleanup?.();
    const unlisted = renderPending(MACHINE_A, "t-3", [THIS_MACHINE, MACHINE_B]);
    await unlisted.reply({ threadId: "t-3", outcome: "remote", machine: MACHINE_B });
    expect(unlisted.redirects).toEqual([]);
    cleanup?.();
    // A fleet of 100: A is not among the 16 listed, but the host counts machines it left out, so A may be one of them.
    const omitted = renderPending(MACHINE_A, "t-4");
    await omitted.reply({ threadId: "t-4", outcome: "remote", machine: MACHINE_B, unreachable: [MACHINE_C], unreachableOmitted: 83 });
    expect(omitted.redirects).toEqual([]);
  });

  it("stays on its machine when the answer names that machine", async () => {
    const view = renderPending(MACHINE_A, "t-cold");
    await view.reply({ threadId: "t-cold", outcome: "remote", machine: MACHINE_A });
    expect(view.redirects).toEqual([]);
    expect(view.status()).toBe("On Machine A · opening…");
  });

  it("opens nothing else when several machines hold the id", async () => {
    const view = renderPending(MACHINE_A, "t-shared");
    await view.reply({ threadId: "t-shared", outcome: "ambiguous", owners: [MACHINE_A, MACHINE_B] });
    expect(view.redirects).toEqual([]);
  });

  it("opens nothing else when no machine has it, and says so", async () => {
    const view = renderPending(MACHINE_A, "t-gone");
    await view.reply({ threadId: "t-gone", outcome: "not_found" });
    expect(view.redirects).toEqual([]);
    expect(view.status()).toBe("On Machine A · this thread isn't there");
  });

  it("does not say the thread isn't there when the answer left out machines that did not answer (A may be one)", async () => {
    const view = renderPending(MACHINE_A, "t-far");
    await view.reply({ threadId: "t-far", outcome: "not_found", unreachable: [MACHINE_C], unreachableOmitted: 83 });
    expect(view.status()).not.toBe("On Machine A · this thread isn't there");
  });
});
