// Capability gating & per-machine wire routing tests for remote settings & providers feeds
// (HostClient + RemoteSettingsFeedRegistry + hostProviderPort(client, machine)).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, HostSettings, MachineRef } from "@goat2/contracts-rs";
import { HostClient, type ProviderFeedState, type RemoteSettingsFeedState } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import { demoProviderEntries } from "./fakeProviders.ts";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

class ManualTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();

  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameListeners.add(cb);
    return () => {
      this.frameListeners.delete(cb);
    };
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => {
      this.stateListeners.delete(cb);
    };
  }
  close(): void {
    this.setState("closed");
  }
  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of [...this.stateListeners]) cb(next);
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameListeners]) cb(frame);
  }
}

function makeHostStatusFrame(subId: string, remoteSettings: boolean): HostFrame {
  return {
    type: "host_status",
    subId,
    pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
    disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
    admission: { running: 0, waiting: 0, maxRuns: null },
    remoteSettings,
  } as unknown as HostFrame;
}

function createClient() {
  const transport = new ManualTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { transport, client };
}

function latestSubId(sent: readonly ClientFrame[], type: ClientFrame["type"]): string | undefined {
  for (let i = sent.length - 1; i >= 0; i -= 1) {
    const frame = sent[i];
    if (frame && frame.type === type && "subId" in frame && typeof frame.subId === "string") {
      return frame.subId;
    }
  }
  return undefined;
}

describe("HostClient remote settings & providers capability gating", () => {
  it("never sends machine-scoped subscribe or write frames to an older host without remoteSettings", async () => {
    const { transport, client } = createClient();
    const statusSubId = latestSubId(transport.sent, "subscribe_host_status");
    expect(statusSubId).toBeDefined();

    const settingsStates: RemoteSettingsFeedState[] = [];
    const providerStates: ProviderFeedState[] = [];
    const stopSettings = client.watchMachineSettings(MAC_B, (s) => settingsStates.push(s));
    const stopProviders = client.watchMachineProviderState(MAC_B, (s) => providerStates.push(s));

    // Before host_status answers, subscriptions stay deferred ("connecting") and nothing leaves on the wire.
    expect(settingsStates.at(-1)?.status).toBe("connecting");
    expect(providerStates.at(-1)?.status).toBe("connecting");
    expect(transport.sent.filter((f) => f.type === "subscribe_settings")).toHaveLength(0);
    expect(transport.sent.filter((f) => f.type === "subscribe_providers")).toHaveLength(0);

    // Older host answers without remoteSettings (false).
    transport.emit(makeHostStatusFrame(statusSubId ?? "", false));
    expect(settingsStates.at(-1)?.status).toBe("refused");
    expect(settingsStates.at(-1)?.refusal).toContain("Mac B");
    expect(providerStates.at(-1)?.status).toBe("refused");
    expect(providerStates.at(-1)?.refusal).toContain("Mac B");
    expect(transport.sent.filter((f) => f.type === "subscribe_settings")).toHaveLength(0);
    expect(transport.sent.filter((f) => f.type === "subscribe_providers")).toHaveLength(0);

    // Writes naming a remote machine fail closed locally without sending any wire frame.
    const updateRes = await client.updateSettings({
      newWorktreesStartFromOrigin: false,
      machine: MAC_B,
    });
    expect(updateRes.ok).toBe(false);
    expect(updateRes.error?.reason).toBe("remote_outdated");

    const setProvRes = await client.command({
      type: "set_provider_instance",
      instanceId: "codex",
      driver: "codex",
      enabled: false,
      machine: MAC_B,
    });
    expect(setProvRes.ok).toBe(false);
    expect(setProvRes.error?.reason).toBe("remote_outdated");

    expect(
      transport.sent.filter(
        (f) => f.type === "update_settings" || f.type === "set_provider_instance",
      ),
    ).toHaveLength(0);

    stopSettings();
    stopProviders();
  });

  it("subscribes, delivers live updates, reconnects, and unsubscribes per remote machine once remoteSettings is advertised", async () => {
    const { transport, client } = createClient();
    const statusSubId = latestSubId(transport.sent, "subscribe_host_status") ?? "";

    const settingsStates: RemoteSettingsFeedState[] = [];
    const stopSettings = client.watchMachineSettings(MAC_B, (s) => settingsStates.push(s));
    expect(transport.sent.filter((f) => f.type === "subscribe_settings")).toHaveLength(0);

    // Host advertises remoteSettings: true -> deferred watch immediately subscribes with machine.
    transport.emit(makeHostStatusFrame(statusSubId, true));
    const subFrame = transport.sent.find((f) => f.type === "subscribe_settings");
    expect(subFrame).toMatchObject({ type: "subscribe_settings", machine: MAC_B });
    const subId = subFrame && "subId" in subFrame ? subFrame.subId : "";

    const remoteSettings: HostSettings = {
      ...DEFAULT_HOST_SETTINGS,
      newWorktreesStartFromOrigin: false,
      computerUseEnabled: false,
    };
    transport.emit({
      type: "settings",
      subId,
      settings: remoteSettings,
      externalMcpInjectionEnabled: true,
    });

    expect(settingsStates.at(-1)).toMatchObject({
      status: "live",
      settings: remoteSettings,
      externalMcpInjectionEnabled: true,
      refusal: null,
    });

    // Disconnect -> disconnected; reconnect + host_status(true) -> fresh subscription.
    transport.setState("closed");
    expect(settingsStates.at(-1)?.status).toBe("disconnected");

    transport.setState("open");
    const statusSubId2 = latestSubId(transport.sent, "subscribe_host_status") ?? "";
    transport.emit(makeHostStatusFrame(statusSubId2, true));
    const settingsSubs = transport.sent.filter((f) => f.type === "subscribe_settings");
    expect(settingsSubs).toHaveLength(2);
    const subId2 = settingsSubs[1] && "subId" in settingsSubs[1] ? settingsSubs[1].subId : "";
    expect(subId2).not.toBe(subId);

    // Unsubscribing sends unsubscribe for the active subId.
    stopSettings();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: subId2 });
  });

  it("routes allowlisted remote provider commands with machine and refuses interactive local-only flows", async () => {
    const { transport, client } = createClient();
    const statusSubId = latestSubId(transport.sent, "subscribe_host_status") ?? "";
    transport.emit(makeHostStatusFrame(statusSubId, true));

    const port = hostProviderPort(client, MAC_B);
    const receivedLists: unknown[][] = [];
    const stopList = port.subscribe((entries) => receivedLists.push([...entries]));

    const provSub = transport.sent.find((f) => f.type === "subscribe_providers");
    expect(provSub).toMatchObject({ type: "subscribe_providers", machine: MAC_B });
    const provSubId = provSub && "subId" in provSub ? provSub.subId : "";

    const macBEntries = demoProviderEntries("2026-12-04T00:00:00.000Z").slice(0, 2);
    transport.emit({
      type: "providers",
      subId: provSubId,
      providers: macBEntries,
    });
    expect(receivedLists.at(-1)).toHaveLength(2);

    // Interactive auth/install/registry flows refuse cleanly without touching the wire.
    await expect(port.call("providerAuth.start", { instanceId: "codex" })).rejects.toThrow(
      /Open GOAT on Mac B/,
    );
    await expect(port.call("providerInstall.start", { instanceId: "codex" })).rejects.toThrow(
      /Open GOAT on Mac B/,
    );
    await expect(port.call("server.searchAcpRegistry", { query: "ki" })).rejects.toThrow(
      /Open GOAT on Mac B/,
    );

    // Allowlisted setProviderInstance sends machine: MAC_B.
    const setPromise = port.call("goat2.setProviderInstance", {
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      displayName: "Codex on Mac B",
      config: { binaryPath: "/opt/mac-b/codex" },
    });
    const setFrame = transport.sent.at(-1);
    expect(setFrame).toMatchObject({
      type: "set_provider_instance",
      instanceId: "codex",
      driver: "codex",
      displayName: "Codex on Mac B",
      config: { binaryPath: "/opt/mac-b/codex" },
      machine: MAC_B,
    });
    const setReqId = setFrame && "reqId" in setFrame ? setFrame.reqId : "";
    transport.emit({ type: "command_result", reqId: setReqId, ok: true, value: {} });
    await expect(setPromise).resolves.toBeUndefined();

    // Allowlisted refreshProviders sends machine: MAC_B and resolves with the fresh remote providers frame.
    const refreshPromise = port.call("server.refreshProviders", { instanceId: "codex" });
    const refreshFrame = transport.sent.at(-1);
    expect(refreshFrame).toMatchObject({
      type: "refresh_providers",
      instanceId: "codex",
      machine: MAC_B,
    });
    const refreshReqId = refreshFrame && "reqId" in refreshFrame ? refreshFrame.reqId : "";
    transport.emit({
      type: "providers",
      subId: provSubId,
      providers: macBEntries,
    });
    transport.emit({ type: "command_result", reqId: refreshReqId, ok: true, value: {} });
    await expect(refreshPromise).resolves.toMatchObject({ providers: macBEntries });

    stopList();
    port.dispose();
  });
});
