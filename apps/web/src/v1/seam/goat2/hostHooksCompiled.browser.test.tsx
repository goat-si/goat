// React Compiler compiles these host hooks since batch 2 of the bailout cleanup (devlog
// 2026-12-09-web-react-compiler-bailouts-batch2): the browser project builds with the compiler, as the app ships.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { HostClient } from "../../../host/client";
import { getActiveHostClient, HostProvider, useMachineOpenState } from "../../../host/HostProvider";
import { useDesktopAgentCursor, type DesktopCursorStatus } from "../../../host/useDesktopAgentCursor";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
});

function mount(node: React.ReactNode) {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(node));
}

type OpenState = ReturnType<typeof useMachineOpenState>;
const IDLE: OpenState = Object.freeze({ status: "idle" });

function fakeMachineClient() {
  const events: string[] = [];
  const listeners = new Map<string, () => void>();
  const states = new Map<string, OpenState>();
  const client = {
    setDocumentHidden: () => {},
    watchMachineOpenState(nodeId: string, cb: () => void) {
      events.push("watch:" + nodeId);
      listeners.set(nodeId, cb);
      return () => {
        events.push("unwatch:" + nodeId);
        listeners.delete(nodeId);
      };
    },
    getMachineOpenState: (nodeId: string): OpenState => states.get(nodeId) ?? IDLE,
  };
  return { client: client as unknown as HostClient, events, listeners, states };
}

it("HostProvider publishes its client while it renders, so first-render readers see it", () => {
  const { client } = fakeMachineClient();
  const seen: Array<HostClient | null> = [];
  function Reader() {
    seen.push(getActiveHostClient());
    return null;
  }
  mount(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Reader /></HostProvider>);
  expect(seen[0]).toBe(client);
});

it("useMachineOpenState subscribes once per client and node and follows the dial outcome", () => {
  const { client, events, listeners, states } = fakeMachineClient();
  const statuses: string[] = [];
  function Probe({ nodeId, tick }: { nodeId: string | null; tick: number }) {
    const state = useMachineOpenState(nodeId);
    statuses.push(tick + ":" + state.status);
    return null;
  }
  const view = (nodeId: string | null, tick: number) => (
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe nodeId={nodeId} tick={tick} /></HostProvider>
  );
  mount(view("studio", 0));
  act(() => root!.render(view("studio", 1)));
  act(() => root!.render(view("studio", 2)));
  // Re-renders with the same client and node keep one subscription.
  expect(events).toEqual(["watch:studio"]);
  const machine = { nodeId: "studio", name: "Studio" };
  states.set("studio", { status: "opening", machine });
  act(() => listeners.get("studio")!());
  expect(statuses.at(-1)).toBe("2:opening");
  act(() => root!.render(view("mini", 3)));
  expect(events).toEqual(["watch:studio", "unwatch:studio", "watch:mini"]);
  act(() => root!.render(view(null, 4)));
  expect(events.at(-1)).toBe("unwatch:mini");
  expect(statuses.at(-1)).toBe("4:idle");
});

it("useDesktopAgentCursor keeps one status object while the desktop cursor is unchanged", () => {
  type Raw = { identity: { targetId: string }; phase: string; needsYou?: boolean; label?: string | null } | null;
  let raw: Raw = { identity: { targetId: "display:1" }, phase: "moving", label: "Finder" };
  const listeners = new Set<() => void>();
  let subscribed = 0;
  const client = {
    subscribeThreadAgentCursor(_threadId: string, listener: () => void) {
      subscribed += 1;
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getThreadDesktopAgentCursor: () => raw,
    getThreadAgentCursor: () => raw,
  } as unknown as HostClient;
  const seen: Array<DesktopCursorStatus | null> = [];
  function Probe({ tick }: { tick: number }) {
    seen.push(useDesktopAgentCursor(client, "t1"));
    return <span data-tick={tick} />;
  }
  mount(<Probe tick={0} />);
  act(() => root!.render(<Probe tick={1} />));
  const first = seen[0]!;
  expect(first).toEqual({ targetId: "display:1", phase: "moving", needsYou: false, label: "Finder" });
  expect(seen[1]).toBe(first);
  // A fresh but equal cursor keeps the same object; a new phase gives a new one.
  raw = { identity: { targetId: "display:1" }, phase: "moving", label: "Finder" };
  act(() => { for (const listener of listeners) listener(); });
  expect(seen.at(-1)).toBe(first);
  raw = { identity: { targetId: "display:1" }, phase: "acting", label: "Finder" };
  act(() => { for (const listener of listeners) listener(); });
  expect(seen.at(-1)).toEqual({ targetId: "display:1", phase: "acting", needsYou: false, label: "Finder" });
  raw = { identity: { targetId: "display:1" }, phase: "hidden" };
  act(() => { for (const listener of listeners) listener(); });
  expect(seen.at(-1)).toBeNull();
  expect(subscribed).toBe(1);
});
