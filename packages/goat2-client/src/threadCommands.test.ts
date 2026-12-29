import { describe, expect, it } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import {
  clearBrowserOwners,
  receiveBrowserOwnerFrame,
  requestHistoryPage,
  requestVcs,
  subscribeBrowserOwners,
  type BrowserOwnerEvent,
  type BrowserOwnerRegistry,
  type HistoryPagePorts,
  type HistoryPageWaiter,
  type VcsRequestPorts,
  type VcsWaiter,
} from "./threadCommands.ts";
import type { FrameOf } from "./wire.ts";

const machine = { nodeId: "n1", name: "Studio" };

type Timer = { cb: () => void; ms: number; live: boolean };
function fakeTimers() {
  const due: Timer[] = [];
  return {
    due,
    port: {
      setTimeout: (cb: () => void, ms: number) => { const t: Timer = { cb, ms, live: true }; due.push(t); return t; },
      clearTimeout: (t: Timer) => { t.live = false; },
    },
    fire() { for (const t of due.splice(0)) if (t.live) t.cb(); },
  };
}

describe("requestVcs", () => {
  const base = (over: Partial<VcsRequestPorts<Timer>> = {}) => {
    const timers = fakeTimers();
    const sent: unknown[] = [];
    const pending = new Map<string, VcsWaiter<Timer>>();
    const ports = {
      connected: true, remotePanels: true, remotePanelsOutdatedMessage: () => "update the host",
      pending, send: (f: unknown) => { sent.push(f); }, timers: timers.port, timeoutMs: 5_000, ...over,
    };
    return { ports, timers, sent, pending };
  };
  const frame = { type: "vcs_diff", reqId: "r1", threadId: "t1" } as never;

  it("refuses while disconnected, for a remote machine on an outdated host, and when send throws", async () => {
    await expect(requestVcs(base({ connected: false }).ports, frame)).rejects.toThrow("Not connected to the host.");
    await expect(requestVcs(base({ remotePanels: false }).ports, { ...(frame as object), machine } as never)).rejects.toThrow("update the host");
    const { ports, pending, timers } = base({ send: () => { throw new Error("socket closed"); } });
    await expect(requestVcs(ports, frame)).rejects.toThrow("socket closed");
    expect(pending.size).toBe(0);
    expect(timers.due[0]?.live).toBe(false);
  });
});

describe("history pages", () => {
  const ports = (over: Partial<HistoryPagePorts<Timer>> = {}) => {
    const timers = fakeTimers();
    const sent: unknown[] = [];
    const pending = new Map<string, HistoryPageWaiter<Timer>>();
    return {
      timers, sent, pending,
      ports: { connected: true, pending, send: (f: unknown) => { sent.push(f); }, timers: timers.port, cancelGraceMs: 7, newId: () => "p1", machineOf: () => undefined, ...over },
    };
  };

  it("validates bounds and connection before sending", () => {
    expect(() => requestHistoryPage(ports({ connected: false }).ports, "t1", 10)).toThrow("Not connected to the host.");
    expect(() => requestHistoryPage(ports().ports, "t1", 0)).toThrow("Invalid history page bounds.");
    expect(() => requestHistoryPage(ports().ports, "t1", 10, 257)).toThrow("Invalid history page bounds.");
  });

  it("sends read_page for a remote thread to its machine and refuses an unknown machine", () => {
    const key = ':remote:["n1","t9"]';
    const ok = ports({ machineOf: () => machine });
    requestHistoryPage(ok.ports, key, 40, 20);
    expect(ok.sent).toEqual([{ type: "read_page", reqId: "p1", threadId: "t9", before: 40, limit: 20, machine }]);
    const missing = ports();
    expect(() => requestHistoryPage(missing.ports, key, 40)).toThrow("Remote machine is unavailable.");
    expect(missing.pending.size).toBe(0);
  });

  it("cancel rejects once and drops the waiter after the grace period", async () => {
    const { ports: p, pending, timers } = ports();
    const page = requestHistoryPage(p, "t1", 5);
    page.cancel();
    page.cancel();
    await expect(page.promise).rejects.toThrow("Agent history request cancelled.");
    expect(pending.has("p1")).toBe(true);
    expect(timers.due[0]?.ms).toBe(7);
    timers.fire();
    expect(pending.has("p1")).toBe(false);
  });
});

describe("browser owner registry", () => {
  const owner = (threadId: string, tabId: string) => ({ type: "browser_tab_owner", threadId, tabId }) as unknown as FrameOf<HostFrame, "browser_tab_owner">;

  it("fences, replays owners and the caught-up marker of a ready thread", () => {
    const reg: BrowserOwnerRegistry = { watchers: new Set(), owners: new Map(), ready: new Map(), unreadable: new Set() };
    const o = owner("t", "tab1");
    reg.owners.set("t", new Map([["tab1", o]]));
    reg.ready.set("t", { type: "browser_tab_owners_caught_up", subId: "sub-0", threadId: "t", ownerEpoch: "e1" });
    const seen: BrowserOwnerEvent[] = [];
    const off = subscribeBrowserOwners(reg, (e) => seen.push(e), () => "sub-1");
    expect(seen).toEqual([
      { type: "browser_tab_owners_reset", threadId: null },
      o,
      { type: "browser_tab_owners_caught_up", subId: "sub-1", threadId: "t", ownerEpoch: "e1" },
    ]);
    seen.length = 0;
    clearBrowserOwners(reg, "t");
    expect(reg.owners.size + reg.ready.size).toBe(0);
    expect(seen).toEqual([{ type: "browser_tab_owners_reset", threadId: "t" }]);
    off();
    expect(reg.watchers.size).toBe(0);
  });

  it("never calls a list complete after a record it could not read, until the next list begins", () => {
    const reg: BrowserOwnerRegistry = { watchers: new Set(), owners: new Map(), ready: new Map(), unreadable: new Set() };
    const record = (tabId: string, sequence: number) => ({ type: "browser_tab_owner", subId: "s", threadId: "t", tabId, sequence, generation: 1, owner: "agent" }) as FrameOf<HostFrame, "browser_tab_owner">;
    const end = { type: "browser_tab_owners_caught_up", subId: "s", threadId: "t", ownerEpoch: "e1", tabsComplete: true } as FrameOf<HostFrame, "browser_tab_owners_caught_up">;
    const seen: BrowserOwnerEvent[] = [];
    subscribeBrowserOwners(reg, (e) => seen.push(e), () => "s");
    receiveBrowserOwnerFrame(reg, record("tab1", 1), "s");
    receiveBrowserOwnerFrame(reg, record("tab2", 0), "s");
    receiveBrowserOwnerFrame(reg, end, "s");
    expect(seen.at(-1)).toMatchObject({ type: "browser_tab_owners_caught_up", ownerEpoch: "e1" });
    expect(seen.at(-1)).not.toHaveProperty("tabsComplete");
    const late: BrowserOwnerEvent[] = [];
    subscribeBrowserOwners(reg, (e) => late.push(e), () => "s");
    expect(late.at(-1)).not.toHaveProperty("tabsComplete");

    clearBrowserOwners(reg, "t");
    receiveBrowserOwnerFrame(reg, record("tab1", 1), "s");
    receiveBrowserOwnerFrame(reg, end, "s");
    expect(seen.at(-1)).toHaveProperty("tabsComplete", true);
  });
});
