// HostClient host_status staging (Part 3 Wave 7): the flags still go out in the order the client always took them, so a
// callback an effect calls synchronously reads the flags it read before, and a repeated status repeats no effect.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

class ManualTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private frameListeners = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void): () => void { this.frameListeners.add(cb); return () => { this.frameListeners.delete(cb); }; }
  onState(): () => void { return () => {}; }
  close(): void {}
  emit(frame: HostFrame): void { for (const cb of [...this.frameListeners]) cb(frame); }
}

const status = (subId: string, extra: Record<string, unknown>): HostFrame => ({
  type: "host_status", subId,
  pressure: { level: "ok", since: "2026-12-09T00:00:00.000Z", reasons: [] },
  disk: { level: "ok", availableBytes: 1, totalBytes: 2 },
  admission: { running: 0, waiting: 0, maxRuns: null },
  ...extra,
}) as unknown as HostFrame;

function setup() {
  const transport = new ManualTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  const sub = transport.sent.find((frame) => frame.type === "subscribe_host_status") as { subId: string } | undefined;
  if (!sub) throw new Error("no subscribe_host_status");
  return { transport, client, statusSubId: sub.subId };
}

describe("HostClient host_status staging", () => {
  it("refuses a waiting remote panel before it takes the new Settings flags", () => {
    const { transport, client, statusSubId } = setup();
    const seen: boolean[] = [];
    client.subscribeVcsStatus({ cwd: "/w", threadId: "t1", machine: MAC_B }, () => {}, () => { seen.push(client.hasRemoteSettingsCapability()); });
    transport.emit(status(statusSubId, { remotePanels: false, remoteSettings: true }));
    expect(seen).toEqual([false]);
    expect(client.hasRemoteSettingsCapability()).toBe(true);
  });

  it("subscribes a waiting remote panel once, and a repeated status sends nothing again", () => {
    const { transport, client, statusSubId } = setup();
    client.subscribeVcsStatus({ cwd: "/w", threadId: "t1", machine: MAC_B }, () => {});
    const subscribes = () => transport.sent.filter((frame) => frame.type === "subscribe_vcs_status").length;
    expect(subscribes()).toBe(0);
    transport.emit(status(statusSubId, { remotePanels: true }));
    expect(subscribes()).toBe(1);
    transport.emit(status(statusSubId, { remotePanels: true }));
    expect(subscribes()).toBe(1);
  });
});

