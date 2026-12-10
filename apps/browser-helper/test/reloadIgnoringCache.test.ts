// reloadIgnoringCache waits for DOMContentLoaded of the document that replaces the current one, never for a
// lifecycle event of the old document, and observes every failure (Page.reload error, timeout) as its own rejection.
import { describe, expect, it } from "vitest";
import { reloadIgnoringCache, type ReloadCdpSession } from "../src/pageAdapterUtils.ts";

type Lifecycle = { readonly frameId: string; readonly loaderId: string; readonly name: string };

function fakeSession(opts: { readonly reloadError?: Error } = {}) {
  const sent: Array<[string, unknown]> = [];
  const listeners = new Set<(event: Lifecycle) => void>();
  let reloaded: () => void = () => undefined;
  const reloadSent = new Promise<void>((resolve) => {
    reloaded = resolve;
  });
  const session: ReloadCdpSession = {
    async send(method, params) {
      sent.push([method, params]);
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main", loaderId: "old" } } };
      if (method === "Page.reload") {
        reloaded();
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
  return { session, sent, listeners, emit, reloadSent };
}

describe("reloadIgnoringCache", () => {
  it("sends Page.reload with ignoreCache and resolves on the new document's DOMContentLoaded only", async () => {
    const fake = fakeSession();
    let settled = false;
    const done = reloadIgnoringCache(fake.session, 5_000).then(() => {
      settled = true;
    });
    await fake.reloadSent;
    fake.emit({ frameId: "main", loaderId: "old", name: "DOMContentLoaded" });
    fake.emit({ frameId: "child", loaderId: "new", name: "DOMContentLoaded" });
    fake.emit({ frameId: "main", loaderId: "new", name: "commit" });
    await Promise.resolve();
    expect(settled).toBe(false);
    fake.emit({ frameId: "main", loaderId: "new", name: "DOMContentLoaded" });
    await done;
    expect(fake.sent).toContainEqual(["Page.reload", { ignoreCache: true }]);
    expect(fake.listeners.size).toBe(0);
  });

  it("rejects when Page.reload fails and stops listening", async () => {
    const fake = fakeSession({ reloadError: new Error("target closed") });
    await expect(reloadIgnoringCache(fake.session, 5_000)).rejects.toThrow("target closed");
    expect(fake.listeners.size).toBe(0);
  });

  it("rejects on timeout when the new document never loads", async () => {
    const fake = fakeSession();
    await expect(reloadIgnoringCache(fake.session, 30)).rejects.toThrow(/timed out/);
    expect(fake.listeners.size).toBe(0);
  });
});
