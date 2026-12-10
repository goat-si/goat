// reloadIgnoringCache waits for DOMContentLoaded of the document that replaces the current one, never for a
// lifecycle event of the old document, observes every failure (Page.reload error, timeout, abort) as its own rejection,
// and never sends Page.reload once the deadline or the abort signal has ended the call, even mid-setup.
import { describe, expect, it } from "vitest";
import { reloadIgnoringCache, type ReloadCdpSession } from "../src/pageAdapterUtils.ts";

type Lifecycle = { readonly frameId: string; readonly loaderId: string; readonly name: string };

function fakeSession(
  opts: { readonly reloadError?: Error; readonly frameTreeGate?: Promise<void>; readonly reloadGate?: Promise<void> } = {},
) {
  const sent: string[] = [];
  const listeners = new Set<(event: Lifecycle) => void>();
  let reloaded: () => void = () => undefined;
  const reloadSent = new Promise<void>((resolve) => {
    reloaded = resolve;
  });
  const session: ReloadCdpSession = {
    async send(method, params) {
      sent.push(method === "Page.reload" ? `${method} ${JSON.stringify(params)}` : method);
      if (method === "Page.getFrameTree") {
        await opts.frameTreeGate;
        return { frameTree: { frame: { id: "main", loaderId: "old" } } };
      }
      if (method === "Page.reload") {
        reloaded();
        await opts.reloadGate;
        if (opts.reloadError) throw opts.reloadError;
      }
      return {};
    },
    on(_event, listener) {
      listeners.add(listener);
    },
    off(_event, listener) {
      listeners.delete(listener);
    },
  };
  const emit = (event: Lifecycle) => {
    for (const listener of [...listeners]) listener(event);
  };
  return { session, connect: async () => session, sent, listeners, emit, reloadSent };
}

/** Lets pending promise continuations run (microtasks only, no timer). */
const tick = async () => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};

describe("reloadIgnoringCache", () => {
  it("sends Page.reload with ignoreCache and resolves on the new document's DOMContentLoaded only", async () => {
    const fake = fakeSession();
    let settled = false;
    const done = reloadIgnoringCache(fake.connect, 5_000).then(() => {
      settled = true;
    });
    await fake.reloadSent;
    fake.emit({ frameId: "main", loaderId: "old", name: "DOMContentLoaded" });
    fake.emit({ frameId: "child", loaderId: "new", name: "DOMContentLoaded" });
    fake.emit({ frameId: "main", loaderId: "new", name: "commit" });
    await tick();
    expect(settled).toBe(false);
    fake.emit({ frameId: "main", loaderId: "new", name: "DOMContentLoaded" });
    await done;
    expect(fake.sent).toContain('Page.reload {"ignoreCache":true}');
    expect(fake.listeners.size).toBe(0);
  });

  it("rejects when Page.reload fails and stops listening", async () => {
    const fake = fakeSession({ reloadError: new Error("target closed") });
    await expect(reloadIgnoringCache(fake.connect, 5_000)).rejects.toThrow("target closed");
    expect(fake.listeners.size).toBe(0);
  });

  it("counts a new document as the reload's only once Page.reload was accepted", async () => {
    let accept: () => void = () => undefined;
    const failing = fakeSession({
      reloadError: new Error("reload refused"),
      reloadGate: new Promise<void>((resolve) => { accept = resolve; }),
    });
    const refused = reloadIgnoringCache(failing.connect, 5_000);
    await failing.reloadSent;
    failing.emit({ frameId: "main", loaderId: "other-navigation", name: "DOMContentLoaded" });
    accept();
    await expect(refused).rejects.toThrow("reload refused");

    let acceptOk: () => void = () => undefined;
    const ok = fakeSession({ reloadGate: new Promise<void>((resolve) => { acceptOk = resolve; }) });
    let settled = false;
    const done = reloadIgnoringCache(ok.connect, 5_000).then(() => {
      settled = true;
    });
    await ok.reloadSent;
    ok.emit({ frameId: "main", loaderId: "new", name: "DOMContentLoaded" });
    await tick();
    expect(settled).toBe(false);
    acceptOk();
    await done;
    expect(ok.listeners.size).toBe(0);
  });

  it("rejects on timeout when the new document never loads", async () => {
    const fake = fakeSession();
    await expect(reloadIgnoringCache(fake.connect, 30)).rejects.toThrow(/timed out/);
    expect(fake.listeners.size).toBe(0);
  });

  it("never sends Page.reload after the deadline passed during setup", async () => {
    let open: () => void = () => undefined;
    const fake = fakeSession({ frameTreeGate: new Promise<void>((resolve) => { open = resolve; }) });
    await expect(reloadIgnoringCache(fake.connect, 10)).rejects.toThrow(/timed out/);
    open();
    await tick();
    expect(fake.sent).toEqual(["Page.getFrameTree"]);
    expect(fake.listeners.size).toBe(0);
  });

  it("never sends Page.reload after an abort during setup, nor any CDP call when already aborted", async () => {
    let open: () => void = () => undefined;
    const fake = fakeSession({ frameTreeGate: new Promise<void>((resolve) => { open = resolve; }) });
    const controller = new AbortController();
    const done = reloadIgnoringCache(fake.connect, 5_000, controller.signal);
    await tick();
    controller.abort();
    await expect(done).rejects.toThrow("navigation_aborted");
    open();
    await tick();
    expect(fake.sent).toEqual(["Page.getFrameTree"]);

    const idle = fakeSession();
    await expect(reloadIgnoringCache(idle.connect, 5_000, AbortSignal.abort())).rejects.toThrow("navigation_aborted");
    await tick();
    expect(idle.sent).toEqual([]);
  });
});
