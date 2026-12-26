// @vitest-environment jsdom
// A thread link this app does not hold: the handler that opens a found thread is held only while the lookup is out.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const locateThread = vi.fn();
const client = { locateThread };
vi.mock("../../host/HostProvider.tsx", () => ({ useClient: () => client, useHostSelector: () => true, getActiveHostClient: () => null }));
const { threadKey } = await import("../../host/threadIdentity.ts");
const { ThreadNotFound } = await import("./threadNotFound.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
let root: Root;
beforeEach(() => { root = createRoot(container); });
afterEach(() => act(() => root.unmount()));
const show = (threadId: string, onRedirect: (key: string) => void) => <ThreadNotFound threadId={threadId} onRedirect={onRedirect} onNewThread={() => {}} />;

describe("ThreadNotFound", () => {
  it("lets go of the handler once the host answered, also when the view renders again", async () => {
    let answer!: (value: unknown) => void;
    locateThread.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    // Every map that took this handler: a kept one would hold all the render closed over.
    const handler = () => {};
    const holders = new Set<Map<unknown, unknown>>();
    const set = Map.prototype.set;
    const spy = vi.spyOn(Map.prototype, "set").mockImplementation(function (this: Map<unknown, unknown>, key, value) {
      if (value === handler) holders.add(this);
      return set.call(this, key, value);
    });
    const held = () => [...holders].filter((map) => [...map.values()].includes(handler)).length;
    try {
      await act(async () => root.render(show("gone", handler)));
      expect(held()).toBe(1);
      await act(async () => answer({ ok: true, value: { outcome: "not_found" } }));
      expect(container.querySelector("[data-thread-not-found=missing]")).not.toBeNull();
      await act(async () => root.render(show("gone", handler)));
      expect(held()).toBe(0);
    } finally {
      spy.mockRestore();
    }
  });

  it("needs every machine's word for a link, and only this machine's for a thread that was open here", async () => {
    const partly = { ok: true, value: { outcome: "not_found", unreachable: [{ nodeId: "n1", name: "mini" }] } };
    locateThread.mockResolvedValue(partly);
    const view = (threadId: string, wasOpen: boolean) => act(async () => root.render(<ThreadNotFound key={threadId} threadId={threadId} wasOpen={wasOpen} onRedirect={() => {}} onNewThread={() => {}} />));
    await view("linked", false);
    expect(container.textContent).toContain("Couldn't check this thread");
    await view("open here", true);
    expect(container.textContent).toContain("This thread was deleted");
    await view(threadKey("open there", { nodeId: "n1" }), true);
    expect(container.textContent).toContain("Couldn't check this thread");
    expect(locateThread).toHaveBeenLastCalledWith("open there");
  });

  it("opens a thread found on another machine with the latest handler", async () => {
    let answer!: (value: unknown) => void;
    locateThread.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    const first = vi.fn();
    const latest = vi.fn();
    await act(async () => root.render(show("away", first)));
    await act(async () => root.render(show("away", latest)));
    await act(async () => answer({ ok: true, value: { outcome: "remote", machine: { nodeId: "n1", name: "mini" } } }));
    expect(first).not.toHaveBeenCalled();
    expect(latest).toHaveBeenCalledTimes(1);
  });
});
