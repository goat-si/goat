// @vitest-environment jsdom
// The four host_status capability hooks share @goat2/client createClientWatch; each keeps its own store.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { useBotModelPolicySupported } from "./botModelPolicyCapability.ts";
import { useBotToolsSupported } from "./botToolsCapability.ts";
import { useHostCapability } from "./hostCapabilityHook.ts";
import { useRemoteThreadContextSupported } from "./remoteThreadContextCapability.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Emit = (enabled: boolean | null) => void;

// Like HostClient: a new watch gets the latest value synchronously.
function fakeClient() {
  const watchers = new Map<string, Set<Emit>>();
  const latest = new Map<string, boolean | null>();
  const watch = (name: string, cb: Emit) => {
    let set = watchers.get(name);
    if (!set) watchers.set(name, (set = new Set()));
    set.add(cb);
    cb(latest.get(name) ?? null);
    return () => { set.delete(cb); };
  };
  const client = {
    watchBotToolsCapability: (cb: Emit) => watch("botTools", cb),
    watchBotModelPolicyCapability: (cb: Emit) => watch("botModelPolicy", cb),
    watchRemoteThreadContextCapability: (cb: Emit) => watch("remoteThreadContext", cb),
    watchHostCapability: (field: string, cb: Emit) => watch(field, cb),
  };
  const emit = (name: string, value: boolean | null) => act(() => { latest.set(name, value); for (const cb of watchers.get(name) ?? []) cb(value); });
  const active = (name: string) => watchers.get(name)?.size ?? 0;
  return { client, emit, active };
}

type Client = ReturnType<typeof fakeClient>["client"];
let renders = 0;
function Probe({ client }: { client: Client | null }) {
  renders++;
  const values = [
    useBotToolsSupported(client),
    useBotModelPolicySupported(client),
    useRemoteThreadContextSupported(client),
    useHostCapability(client, "botWorkLedger"),
    useHostCapability(client, "botStallAlerts"),
  ];
  return <output>{values.map((value) => String(value)).join(",")}</output>;
}

let root: Root | null = null;
let host: HTMLElement | null = null;
const mount = (client: Client | null, copies = 1) => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<>{Array.from({ length: copies }, (_, i) => <Probe key={i} client={client} />)}</>));
};
const shown = () => host!.querySelector("output")!.textContent;

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  renders = 0;
});

describe("host capability hooks", () => {
  it("read null until the host answers, then each flag on its own, with one watch per client and flag", () => {
    const { client, emit, active } = fakeClient();
    mount(client, 2);
    expect(shown()).toBe("null,null,null,null,null");
    const flags = ["botTools", "botModelPolicy", "remoteThreadContext", "botWorkLedger", "botStallAlerts"];
    expect(flags.map(active)).toEqual([1, 1, 1, 1, 1]);
    emit("botTools", true);
    emit("remoteThreadContext", false);
    emit("botWorkLedger", true);
    expect(shown()).toBe("true,null,false,true,null");
    const before = renders;
    emit("botTools", true);
    expect(renders).toBe(before);
  });

  it("stops every watch on unmount and starts a new one on the next mount", () => {
    const { client, emit, active } = fakeClient();
    const flags = ["botTools", "botModelPolicy", "remoteThreadContext", "botWorkLedger", "botStallAlerts"];
    mount(client);
    emit("botModelPolicy", true);
    expect(shown()).toBe("null,true,null,null,null");
    act(() => root!.unmount());
    root = null;
    expect(flags.map(active)).toEqual([0, 0, 0, 0, 0]);
    host!.remove();
    mount(client);
    expect(shown()).toBe("null,true,null,null,null");
    expect(flags.map(active)).toEqual([1, 1, 1, 1, 1]);
    emit("botModelPolicy", false);
    expect(shown()).toBe("null,false,null,null,null");
  });

  it("reads null without a client or without its watch method", () => {
    mount(null);
    expect(shown()).toBe("null,null,null,null,null");
    act(() => root!.unmount());
    host!.remove();
    mount({} as Client);
    expect(shown()).toBe("null,null,null,null,null");
  });
});
