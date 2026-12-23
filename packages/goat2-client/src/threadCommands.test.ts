import { describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, HostFrame } from "@goat2/contracts-rs";
import {
  THREAD_WRONG_FRAME_MESSAGE,
  acquireThreadWatch,
  attachmentUploadUrlAnswer,
  attachmentUploadUrlCommand,
  clearAllAgentCursors,
  clearBrowserOwners,
  clearThreadAgentCursors,
  closeThreadView,
  planReadOlder,
  receiveBrowserOwnerFrame,
  releaseThreadWatch,
  requestHistoryPage,
  requestVcs,
  subscribeAgentCursor,
  subscribeBrowserOwners,
  subscribeThreadAgentCursor,
  threadAgentCursor,
  threadAgentCursors,
  uploadHttpBase,
  vcsAnswerValue,
  vcsRequestFrame,
  withThreadTarget,
  type AgentCursorRegistry,
  type BrowserOwnerEvent,
  type BrowserOwnerRegistry,
  type HistoryPagePorts,
  type HistoryPageWaiter,
  type VcsRequestPorts,
  type VcsWaiter,
} from "./threadCommands.ts";
import { foldBrowserOwnerFrame } from "./frameRouter.ts";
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

describe("thread-scoped frames", () => {
  it("withThreadTarget names the raw id and only a remote machine", () => {
    expect(withThreadTarget({ type: "terminal_open", threadId: ":remote:x", cwd: "/w" }, { threadId: "t1", machine }))
      .toEqual({ type: "terminal_open", threadId: "t1", cwd: "/w", machine });
    expect(withThreadTarget({ threadId: "t1" }, { threadId: "t1" })).toEqual({ threadId: "t1" });
  });

  it("vcsRequestFrame builds a scoped vcs frame with the given reqId", () => {
    const frame = vcsRequestFrame("vcs_diff", { threadId: "k", scope: { kind: "thread" } } as never, { threadId: "t1", machine }, "r1");
    expect(frame).toMatchObject({ type: "vcs_diff", reqId: "r1", threadId: "t1", machine });
  });

  it("vcsAnswerValue decodes each answer kind and refuses a mismatched frame", () => {
    const diff = { files: [] };
    expect(vcsAnswerValue("vcs_diff", { type: "vcs_diff", reqId: "r", diff } as never)).toBe(diff);
    const patch = { patch: "x" };
    expect(vcsAnswerValue("vcs_patch", { type: "vcs_patch", reqId: "r", patch } as never)).toBe(patch);
    const list = { commits: [] };
    expect(vcsAnswerValue("vcs_commits", { type: "vcs_commits", reqId: "r", list } as never)).toBe(list);
    const contents = { oldText: "a", newText: "b" };
    expect(vcsAnswerValue("vcs_diff_file_contents", { type: "vcs_diff_file_contents", reqId: "r", contents } as never)).toBe(contents);
    expect(() => vcsAnswerValue("vcs_patch", { type: "vcs_diff", reqId: "r", diff } as never)).toThrow(THREAD_WRONG_FRAME_MESSAGE);
  });
});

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

  it("sends the frame, keeps a waiter and times out with a clear message", async () => {
    const { ports, timers, sent, pending } = base();
    const answer = requestVcs(ports, frame);
    expect(sent).toEqual([frame]);
    expect(pending.has("r1")).toBe(true);
    expect(timers.due[0]?.ms).toBe(5_000);
    timers.fire();
    await expect(answer).rejects.toThrow("Timed out waiting for diff response from the host.");
    expect(pending.size).toBe(0);
  });

  it("resolves through the waiter the frame handler settles", async () => {
    const { ports, pending } = base();
    const answer = requestVcs(ports, frame);
    const reply = { type: "vcs_diff", reqId: "r1", diff: {} } as never;
    pending.get("r1")!.resolve(reply);
    await expect(answer).resolves.toBe(reply);
  });

  it("refuses while disconnected, for a remote machine on an outdated host, and when send throws", async () => {
    await expect(requestVcs(base({ connected: false }).ports, frame)).rejects.toThrow("Not connected to the host.");
    await expect(requestVcs(base({ remotePanels: false }).ports, { ...(frame as object), machine } as never)).rejects.toThrow("update the host");
    const { ports, pending, timers } = base({ send: () => { throw new Error("socket closed"); } });
    await expect(requestVcs(ports, frame)).rejects.toThrow("socket closed");
    expect(pending.size).toBe(0);
    expect(timers.due[0]?.live).toBe(false);
  });
});

describe("attachment upload URL", () => {
  it("builds the command with an optional thread", () => {
    const attachment = { name: "a.png", mimeType: "image/png", sizeBytes: 3 } as never;
    expect(attachmentUploadUrlCommand({ attachment })).toEqual({ type: "create_attachment_upload_url", attachment });
    expect(attachmentUploadUrlCommand({ threadId: "t1", attachment })).toEqual({ type: "create_attachment_upload_url", threadId: "t1", attachment });
  });

  it("maps the host answer to ok, unavailable or failed", () => {
    const upload = { url: "/u" } as never;
    expect(attachmentUploadUrlAnswer({ ok: true, value: { attachmentUpload: upload } })).toEqual({ ok: true, value: upload });
    expect(attachmentUploadUrlAnswer({ ok: true, value: {} })).toEqual({ ok: false, kind: "failed" });
    const notAvailable = { reason: "not_available", message: "no" } as never;
    expect(attachmentUploadUrlAnswer({ ok: false, error: notAvailable })).toEqual({ ok: false, kind: "unavailable", error: notAvailable });
    expect(attachmentUploadUrlAnswer({ ok: false })).toEqual({ ok: false, kind: "failed" });
  });

  it("prefers the page origin over the transport's upload base", () => {
    expect(uploadHttpBase("http://page", "http://demo")).toBe("http://page");
    expect(uploadHttpBase(null, "http://demo")).toBe("http://demo");
    expect(uploadHttpBase(null, undefined)).toBeNull();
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

describe("planReadOlder", () => {
  const thread = { hasOlder: true, pageReqId: null, lines: [{ seq: 30 }], childHasOlder: false, inherited: { nextCursor: { seq: 2 } } } as never;

  it("skips when nothing older is known or a page is in flight", () => {
    expect(planReadOlder({ thread: { hasOlder: false, pageReqId: null, lines: [] }, threadId: "t1", machine: undefined, reqId: "r", limit: 50 })).toBeNull();
    expect(planReadOlder({ thread: { hasOlder: true, pageReqId: "x", lines: [] }, threadId: "t1", machine: undefined, reqId: "r", limit: 50 })).toBeNull();
  });

  it("asks for the inherited page once the child is exhausted", () => {
    expect(planReadOlder({ thread, threadId: "t1", machine: undefined, reqId: "r", limit: 50 })).toEqual({
      kind: "send", cursor: { seq: 2 },
      frame: { type: "read_page", reqId: "r", threadId: "t1", before: 30, limit: 50, includeInherited: true, inheritedCursor: { seq: 2 } },
    });
  });

  it("routes a remote thread to its machine or reports it unavailable", () => {
    const key = ':remote:["n1","t9"]';
    expect(planReadOlder({ thread, threadId: key, machine: undefined, reqId: "r", limit: 5 })).toEqual({ kind: "unavailable", error: "Remote machine is unavailable." });
    const plan = planReadOlder({ thread: { hasOlder: true, pageReqId: null, lines: [], childHasOlder: true }, threadId: key, machine, reqId: "r", limit: 5 });
    expect(plan).toEqual({ kind: "send", cursor: undefined, frame: { type: "read_page", reqId: "r", threadId: "t9", before: 1, limit: 5, includeInherited: true, machine } });
  });
});

describe("thread watches", () => {
  it("counts views and reports the first and the last", () => {
    const watched = new Map<string, number>();
    expect(acquireThreadWatch(watched, "t")).toBe(true);
    expect(acquireThreadWatch(watched, "t")).toBe(false);
    expect(releaseThreadWatch(watched, "t")).toBe(false);
    expect(releaseThreadWatch(watched, "t")).toBe(true);
    expect(watched.has("t")).toBe(false);
  });

  it("keeps the most recently closed threads and evicts only unwatched ones", () => {
    const watched = new Set(["a"]);
    expect(closeThreadView(["a", "b", "c"], "d", 2, (id) => watched.has(id))).toEqual({ closed: ["c", "d"], evicted: ["b"] });
    expect(closeThreadView(["d", "c"], "d", 5, () => false)).toEqual({ closed: ["c", "d"], evicted: [] });
  });
});

const snap = (targetId: string, phase = "moving") => ({ identity: { targetId }, phase }) as unknown as AgentCursorSnapshot;

describe("agent cursor registry", () => {
  const registry = (): AgentCursorRegistry<{ threadId: string; snapshot: AgentCursorSnapshot }> => ({
    watchers: new Set(), resetWatchers: new Set(), last: new Map(), byThread: new Map(), threadWatchers: new Map(),
  });

  it("replays the last cursors to a new subscriber and unsubscribes both listeners", () => {
    const reg = registry();
    const event = { threadId: "t", snapshot: snap("app") };
    reg.last.set("t\u0000app", event);
    const seen: unknown[] = [];
    const onReset = vi.fn();
    const off = subscribeAgentCursor(reg, (e) => seen.push(e), onReset);
    expect(seen).toEqual([event]);
    off();
    expect(reg.watchers.size + reg.resetWatchers.size).toBe(0);
  });

  it("selects by target, the desktop cursor first, else the newest", () => {
    const reg = registry();
    const a = snap("a"), b = snap("b");
    reg.byThread.set("t", new Map([["a", a], ["b", b]]));
    expect(threadAgentCursors(reg, "t")).toEqual([a, b]);
    expect(threadAgentCursor(reg, "t", "a", () => null)).toBe(a);
    expect(threadAgentCursor(reg, "t", undefined, () => null)).toBe(b);
    expect(threadAgentCursor(reg, "t", undefined, () => a)).toBe(a);
    expect(threadAgentCursor(reg, "none", undefined, () => a)).toBeNull();
  });

  it("clears one thread or all, waking resets and that thread's subscribers", () => {
    const reg = registry();
    reg.last.set("t\u0000a", { threadId: "t", snapshot: snap("a") });
    reg.last.set("u\u0000a", { threadId: "u", snapshot: snap("a") });
    reg.byThread.set("t", new Map([["a", snap("a")]]));
    reg.byThread.set("u", new Map([["a", snap("a")]]));
    const resets: Array<string | null> = [];
    reg.resetWatchers.add((id) => resets.push(id));
    const wakeT = vi.fn();
    const offT = subscribeThreadAgentCursor(reg, "t", wakeT);
    clearThreadAgentCursors(reg, "t");
    expect([...reg.last.keys()]).toEqual(["u\u0000a"]);
    expect(wakeT).toHaveBeenCalledTimes(1);
    clearAllAgentCursors(reg);
    expect(resets).toEqual(["t", null]);
    expect(reg.byThread.size + reg.last.size).toBe(0);
    offT();
    expect(reg.threadWatchers.size).toBe(0);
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

  it("tells a late listener that the host's tab list was complete, and adds nothing an older host did not say", () => {
    const frame = (threadId: string, extra: object = {}) =>
      ({ type: "browser_tab_owners_caught_up", subId: "sub-1", threadId, ownerEpoch: "e1", ...extra }) as FrameOf<HostFrame, "browser_tab_owners_caught_up">;
    const reg: BrowserOwnerRegistry = { watchers: new Set(), owners: new Map(), ready: new Map(), unreadable: new Set() };
    expect(foldBrowserOwnerFrame(reg.owners, reg.ready, frame("full", { tabsComplete: true }), "sub-1")).toBe("notify");
    expect(foldBrowserOwnerFrame(reg.owners, reg.ready, frame("older"), "sub-1")).toBe("notify");
    const seen: BrowserOwnerEvent[] = [];
    subscribeBrowserOwners(reg, (e) => seen.push(e), () => "sub-2");
    expect(seen.slice(1)).toEqual([
      { type: "browser_tab_owners_caught_up", subId: "sub-2", threadId: "full", ownerEpoch: "e1", tabsComplete: true },
      { type: "browser_tab_owners_caught_up", subId: "sub-2", threadId: "older", ownerEpoch: "e1" },
    ]);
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
