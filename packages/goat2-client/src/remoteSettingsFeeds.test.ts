// Per-machine remote settings and provider feeds shared by Web and the phone (Part 3 slice 5C).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import {
  RemoteSettingsFeedRegistry,
  remoteMachineLabel,
  remoteOutdatedCommandError,
  remoteSettingsOutdatedError,
  type RemoteProviderFeedState,
  type RemoteSettingsFeedState,
} from "./remoteSettingsFeeds.ts";

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

interface Entry {
  readonly id: string;
}

function setup(capability: boolean | null = true) {
  const sent: ClientFrame[] = [];
  const watcherErrors: unknown[] = [];
  let open = true;
  let cap = capability;
  let counter = 0;
  const registry = new RemoteSettingsFeedRegistry<Entry>(
    {
      isOpen: () => open,
      capability: () => cap,
      send: (frame) => sent.push(frame),
      nextSubId: (prefix) => prefix + "-" + ++counter,
    },
    {
      sanitizeProviders: (raw) =>
        Array.isArray(raw) ? raw.filter((e): e is Entry => typeof (e as { id?: unknown } | null)?.id === "string") : [],
      onWatcherError: (error) => watcherErrors.push(error),
    },
  );
  return {
    registry,
    sent,
    watcherErrors,
    setOpen: (value: boolean) => (open = value),
    setCap: (value: boolean | null) => (cap = value),
  };
}

const frame = (value: unknown) => value as HostFrame;

describe("RemoteSettingsFeedRegistry", () => {
  it("shares one settings subscription per machine and unsubscribes after the last watcher", () => {
    const { registry, sent } = setup();
    const a: RemoteSettingsFeedState[] = [];
    const b: RemoteSettingsFeedState[] = [];
    const stopA = registry.watchSettings(MAC_B, (s) => a.push(s));
    const stopB = registry.watchSettings(MAC_B, (s) => b.push(s));
    expect(sent).toEqual([{ type: "subscribe_settings", subId: "remote-settings-node-mac-b-1", machine: MAC_B }]);
    expect(registry.handleFrame(frame({ type: "settings", subId: "remote-settings-node-mac-b-1", settings: { x: 1 }, externalMcpInjectionEnabled: true }))).toBe(true);
    expect(a.at(-1)).toMatchObject({ status: "live", settings: { x: 1 }, externalMcpInjectionEnabled: true });
    expect(b.map((s) => s.status)).toEqual(["connecting", "live"]);
    stopA();
    stopB();
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: "remote-settings-node-mac-b-1" });
    expect(registry.handleFrame(frame({ type: "settings", subId: "remote-settings-node-mac-b-1", settings: {} }))).toBe(false);
  });

  it("refuses without sending machine frames when the host is older", () => {
    const { registry, sent } = setup(false);
    const states: RemoteSettingsFeedState[] = [];
    registry.watchSettings(MAC_B, (s) => states.push(s));
    expect(sent).toEqual([]);
    expect(states.at(-1)?.refusal).toBe("This host runs an older GOAT 2; update it to manage settings on Mac B.");
  });

  it("waits for host_status, then subscribes when the capability arrives", () => {
    const harness = setup(null);
    const states: RemoteProviderFeedState<Entry>[] = [];
    harness.registry.watchProviderState(MAC_B, (s) => states.push(s));
    expect(harness.sent).toEqual([]);
    expect(states.at(-1)?.status).toBe("connecting");
    harness.setCap(true);
    harness.registry.onCapabilityChanged();
    expect(harness.sent).toEqual([{ type: "subscribe_providers", subId: "remote-providers-node-mac-b-1", machine: MAC_B }]);
  });

  it("sanitizes provider lists with the injected sanitizer and reports refusals", () => {
    const { registry } = setup();
    const lists: Entry[][] = [];
    const refusals: string[] = [];
    const feeds: RemoteProviderFeedState<Entry>[] = [];
    registry.watchProviders(MAC_B, (list) => lists.push(list));
    registry.watchProviderState(MAC_B, (s) => feeds.push(s));
    registry.onProvidersRefused(MAC_B, (m) => refusals.push(m));
    registry.handleFrame(frame({ type: "providers", subId: "remote-providers-node-mac-b-1", providers: [{ id: "codex" }, { bad: 1 }], providerHandoff: true }));
    expect(lists).toEqual([[{ id: "codex" }]]);
    expect(feeds.at(-1)).toMatchObject({ status: "live", providers: [{ id: "codex" }], providerHandoff: true });
    registry.handleFrame(frame({ type: "error", subId: "remote-providers-node-mac-b-1", code: "remote_unreachable", message: "" }));
    expect(refusals).toEqual(["remote_unreachable"]);
    expect(feeds.at(-1)).toMatchObject({ status: "refused", providers: [{ id: "codex" }] });
  });

  it("bumps generation per subscription and tells feed watchers before refusal listeners", () => {
    const { registry } = setup();
    const order: string[] = [];
    const feeds: RemoteProviderFeedState<Entry>[] = [];
    registry.watchProviderState(MAC_B, (s) => {
      feeds.push(s);
      order.push("feed:" + s.status);
    });
    registry.onProvidersRefused(MAC_B, () => order.push("refused"));
    registry.handleFrame(frame({ type: "providers", subId: "remote-providers-node-mac-b-1", providers: [], providerHandoff: true }));
    registry.handleFrame(frame({ type: "error", subId: "remote-providers-node-mac-b-1", code: "denied", message: "no" }));
    expect(order).toEqual(["feed:connecting", "feed:live", "feed:refused", "refused"]);
    expect(feeds.map((s) => [s.generation, s.providerHandoff])).toEqual([
      [1, false],
      [1, true],
      [1, false],
    ]);
  });

  it("marks feeds disconnected on close and resubscribes on open", () => {
    const harness = setup();
    const states: RemoteSettingsFeedState[] = [];
    harness.registry.watchSettings(MAC_B, (s) => states.push(s));
    harness.setOpen(false);
    harness.registry.onClosed();
    expect(states.at(-1)?.status).toBe("disconnected");
    harness.setOpen(true);
    harness.registry.onOpen();
    expect(harness.sent.filter((f) => f.type === "subscribe_settings")).toHaveLength(2);
  });

  it("hands a throwing settings watcher to the injected reporter and keeps publishing", () => {
    const { registry, watcherErrors } = setup();
    const seen: string[] = [];
    registry.watchSettings(MAC_B, () => {
      throw new Error("boom");
    });
    registry.watchSettings(MAC_B, (s) => seen.push(s.status));
    registry.handleFrame(frame({ type: "settings", subId: "remote-settings-node-mac-b-1", settings: {} }));
    expect(watcherErrors).toHaveLength(2);
    expect(seen).toEqual(["connecting", "live"]);
  });
});

describe("outdated errors", () => {
  it("label the machine by name, falling back to its node id", () => {
    expect(remoteMachineLabel({ nodeId: "n1", name: "  " })).toBe("n1");
    expect(remoteSettingsOutdatedError(MAC_B)).toEqual({
      code: "failed_precondition",
      reason: "remote_outdated",
      message: "This host runs an older GOAT 2; update it to manage settings on Mac B.",
      retryable: false,
    });
    expect(remoteOutdatedCommandError("x")).toEqual({ code: "failed_precondition", reason: "remote_outdated", message: "x", retryable: false });
  });
});
