// Per-machine remote settings and provider feeds shared by Web and the phone (Part 3 slice 5C).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import {
  RemoteSettingsFeedRegistry,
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
  it("refuses without sending machine frames when the host is older", () => {
    const { registry, sent } = setup(false);
    const states: RemoteSettingsFeedState[] = [];
    registry.watchSettings(MAC_B, (s) => states.push(s));
    expect(sent).toEqual([]);
    expect(states.at(-1)?.refusal).toBe("This host runs an older GOAT 2; update it to manage settings on Mac B.");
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
});
