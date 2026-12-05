import { expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

class TransportFixture implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private states = new Set<(state: ConnectionState) => void>();
  private frames = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onState(cb: (state: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  change(state: ConnectionState) { this.state = state; for (const cb of this.states) cb(state); }
  emit(frame: HostFrame) { for (const cb of this.frames) cb(frame); }
  close() { this.change("closed"); }
}

it("keeps remote clone subscriptions scoped by machine and clone across reconnects", () => {
  const transport = new TransportFixture();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  transport.change("open");
  const first: unknown[] = [];
  const second: unknown[] = [];
  const a = { nodeId: "a", name: "A" };
  const b = { nodeId: "b", name: "B" };
  const stopA = client.watchScopedProjectClone(a, "same-id", (feed) => first.push(feed));
  const stopB = client.watchScopedProjectClone(b, "same-id", (feed) => second.push(feed));
  const subscriptions = transport.sent.filter((frame) => frame.type === "subscribe_project_clones");
  expect(subscriptions).toHaveLength(2);
  expect(subscriptions[0]).toMatchObject({ machine: a, cloneId: "same-id" });
  expect(subscriptions[1]).toMatchObject({ machine: b, cloneId: "same-id" });
  transport.emit({ type: "project_clones", subId: subscriptions[0]!.subId, clones: [] });
  expect(first).toHaveLength(1);
  expect(second).toHaveLength(0);
  transport.change("closed");
  transport.change("open");
  const again = transport.sent.filter((frame) => frame.type === "subscribe_project_clones");
  expect(again).toHaveLength(4);
  expect(again[2]).toMatchObject({ machine: a, cloneId: "same-id" });
  expect(again[3]).toMatchObject({ machine: b, cloneId: "same-id" });
  transport.emit({ type: "project_clones", subId: subscriptions[0]!.subId, clones: [] });
  expect(first).toHaveLength(1);
  transport.emit({ type: "project_clones", subId: again[2]!.subId, clones: [] });
  expect(first).toHaveLength(2);
  stopA(); stopB(); client.close();
});
