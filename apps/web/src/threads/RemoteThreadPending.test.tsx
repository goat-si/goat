// @vitest-environment jsdom
// Follow-up of #4464 (AUDIT-SAME-PEN-UNIFIED-UX): an open thread on machine A whose card has not arrived asks the host
// where it is (locate_thread). When the one answer names another machine, or this one, the view opens the thread
// there instead of waiting on A; an answer naming A, several machines or none opens nothing else.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MachineRef, ThreadLocation } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { RemoteThreadPending } from "./ThreadMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MACHINE_A = { nodeId: "peer-a", name: "Machine A" };
const MACHINE_B = { nodeId: "peer-b", name: "Machine B" };
const MACHINE_C = { nodeId: "peer-c", name: "Machine C" };

type LocateResult = Awaited<ReturnType<HostClient["locateThread"]>>;

let cleanup: (() => void) | null = null;
afterEach(() => cleanup?.());

function renderPending(machine: MachineRef, threadId: string) {
  let resolveLocate: (result: LocateResult) => void = () => {};
  const located = new Promise<LocateResult>((resolve) => { resolveLocate = resolve; });
  const asked: string[] = [];
  // The machine is linked (open) and the cards are settled, so the view asks the host at once.
  const openState = { status: "open", machine };
  const client = {
    setDocumentHidden: () => {},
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
      children: createElement(RemoteThreadPending, { machine, threadId, settled: true, onRedirect: (key: string) => void redirects.push(key) }),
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

describe("RemoteThreadPending follows its own locate_thread answer", () => {
  it("opens the thread on the other machine the one answer names", async () => {
    const view = renderPending(MACHINE_A, "t-child");
    expect(view.asked).toEqual(["t-child"]);
    await view.reply({ threadId: "t-child", outcome: "remote", machine: MACHINE_B });
    expect(view.redirects).toEqual([threadKey("t-child", MACHINE_B)]);
  });

  it("opens the thread on this machine when the host holds it itself", async () => {
    const view = renderPending(MACHINE_A, "t-here");
    await view.reply({ threadId: "t-here", outcome: "local" });
    expect(view.redirects).toEqual(["t-here"]);
  });

  it("stays on its machine when the answer names that machine", async () => {
    const view = renderPending(MACHINE_A, "t-cold");
    await view.reply({ threadId: "t-cold", outcome: "remote", machine: MACHINE_A });
    expect(view.redirects).toEqual([]);
    expect(view.status()).toBe("On Machine A · opening…");
  });

  it("opens nothing else when several machines hold the id", async () => {
    const view = renderPending(MACHINE_A, "t-shared");
    await view.reply({ threadId: "t-shared", outcome: "ambiguous", owners: [MACHINE_B, MACHINE_C] });
    expect(view.redirects).toEqual([]);
  });

  it("opens nothing else when no machine has it, and says so", async () => {
    const view = renderPending(MACHINE_A, "t-gone");
    await view.reply({ threadId: "t-gone", outcome: "not_found" });
    expect(view.redirects).toEqual([]);
    expect(view.status()).toBe("On Machine A · this thread isn't there");
  });
});
