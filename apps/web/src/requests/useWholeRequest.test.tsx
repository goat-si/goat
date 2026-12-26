// @vitest-environment jsdom
// "Load the whole request": what is shown must be the text of this request, from this thread, and all of it.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import type { RequestOpened, TurnItem } from "../host/wire.ts";
import { useWholeRequest } from "./useWholeRequest.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-26T00:00:10Z";
const STUDIO: MachineRef = { nodeId: "peer-1", name: "Mac Studio" };
const request = (patch: Partial<RequestOpened> = {}) => ({ requestId: "req-1", runId: "r1", itemId: "it-1", kind: "approval", summary: "cut", openedAt: AT, ...patch }) as RequestOpened;
const approval = (prompt: string, patch: object = {}) => ({ ...makeItem("t1", "r1", "it-1", AT, { type: "approval_request", requestId: "req-1", requestKind: "command", prompt } as never), ...patch }) as TurnItem;

let end: (() => void) | null = null;
afterEach(() => { end?.(); end = null; });

type Place = { readonly threadId: string; readonly machine?: MachineRef; readonly request: RequestOpened };
/** The hook in a thread. The host answers a read when the test says so. */
function mount(first: Place) {
  const sent: object[] = [];
  const waiting: Array<(item: TurnItem) => void> = [];
  const client = { command: (frame: object) => new Promise((done) => { sent.push(frame); waiting.push((turnItem) => done({ ok: true, value: { turnItem } })); }) } as unknown as HostClient;
  let now!: ReturnType<typeof useWholeRequest>;
  function Probe({ threadId, machine, request: open }: Place) {
    now = useWholeRequest({ client, threadId, machine, scope: (machine?.nodeId ?? "") + "/" + threadId, openRequests: [open], requestItems: {} });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const show = (place: Place) => act(() => root.render(<Probe {...place} />));
  show(first);
  end = () => act(() => root.unmount());
  return {
    sent, show,
    isAllThereIs: () => now.noMore.has("req-1"),
    prompt: () => (now.requestItems["req-1"] as { readonly prompt?: string } | undefined)?.prompt,
    read: (requestId = "req-1") => { const done = now.load(requestId); return async (item: TurnItem) => { let ok = false; await act(async () => { waiting.shift()!(item); ok = await done; }); return ok; }; },
  };
}

describe("the whole request", () => {
  it("is read for its own item, run and machine", async () => {
    const here = mount({ threadId: "t1", request: request() });
    here.read();
    expect(here.sent).toEqual([{ type: "get_turn_item", threadId: "t1", itemId: "it-1", runId: "r1" }]);
    end?.();
    const there = mount({ threadId: "t1", machine: STUDIO, request: request() });
    there.read();
    expect(there.sent).toEqual([{ type: "get_turn_item", threadId: "t1", itemId: "it-1", runId: "r1", machine: STUDIO }]);
  });

  it("without a run is known by the id of the request in its item", async () => {
    const dock = mount({ threadId: "t1", request: request({ runId: null }) });
    expect(await dock.read()(approval("git push --force", { requestId: "req-0" }))).toBe(false);
    expect(dock.prompt()).toBeUndefined();
    expect(await dock.read()(approval("rm -rf build"))).toBe(true);
    expect(dock.prompt()).toBe("rm -rf build");
  });

  it("with a gap in its text is shown, and there is no more to load", async () => {
    const dock = mount({ threadId: "t1", request: request() });
    expect(await dock.read()(approval("rm -rf build"))).toBe(true);
    expect(dock.isAllThereIs()).toBe(false);
    const gap = "echo start\n… [70000 bytes left out] …\necho end";
    expect(await dock.read()(approval(gap))).toBe(true);
    expect([dock.prompt(), dock.isAllThereIs()]).toEqual([gap, true]);
    expect(await dock.read()(approval("ls", { reason: gap }))).toBe(true);
    expect(dock.isAllThereIs()).toBe(true);
    dock.show({ threadId: "t2", request: request() });
    expect(dock.isAllThereIs()).toBe(false);
  });

  // Two threads, or one thread id on two machines, can use the same ids for their requests and items.
  it.each([["another thread", { threadId: "t2" }], ["the same thread id on another machine", { threadId: "t1", machine: STUDIO }]])("never shows in %s", async (_name, other) => {
    const dock = mount({ threadId: "t1", request: request() });
    expect(await dock.read()(approval("rm -rf build"))).toBe(true);
    dock.show({ ...other, request: request() });
    expect(dock.prompt()).toBeUndefined();
    // Not even after the other one has loaded a request of its own.
    dock.show({ ...other, request: request({ requestId: "req-2", itemId: "it-2" }) });
    expect(await dock.read("req-2")(approval("ls", { id: "it-2", requestId: "req-2" }))).toBe(true);
    dock.show({ ...other, request: request() });
    expect(dock.prompt()).toBeUndefined();
    // Nor does an answer that arrives after the person went on.
    dock.show({ threadId: "t1", request: request() });
    const late = dock.read();
    dock.show({ ...other, request: request() });
    await late(approval("rm -rf build"));
    expect(dock.prompt()).toBeUndefined();
    // What was loaded for the other one does not mix with it.
    expect(await dock.read()(approval("ls"))).toBe(true);
    expect(dock.prompt()).toBe("ls");
    dock.show({ threadId: "t1", request: request() });
    expect(dock.prompt()).toBeUndefined();
  });
});
