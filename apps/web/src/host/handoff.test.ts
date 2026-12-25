import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { HostClient } from "./client.ts";
import type { ProviderFeedState } from "@goat2/client";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { isKnownHandoffTarget, type HandoffTarget } from "@goat2/contracts-rs";

type Result = Extract<HostFrame, { type: "command_result" }>;

// Lane P3-V stage 0: a take over is state-free and repeatable, so the demo host answers every call
// afresh (no replay, rechecked after the request closes), but reserves its clientRequestId so
// another command reusing it conflicts, in either order.
it("answers each handoff_take_over afresh and reserves its key", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const received: HostFrame[] = [];
  host.onFrame((frame) => received.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const thread = host.world.threads["t-main"]!;
  (host as unknown as { append: (t: unknown, line: object) => void }).append(thread, {
    type: "request.opened", requestId: "handoff:1", runId: null, itemId: null, kind: "handoff",
    summary: "Finish a step in Sign in", origin: "agent",
    handoff: { target: { kind: "browser", tabId: "tab-1" }, title: "Finish a step in Sign in", location: "The agent's browser tab on this environment." },
  });
  const tick = () => new Promise((resolve) => setTimeout(resolve, 5));
  const send = (frame: object) => host.send(frame as ClientFrame);
  const take = { type: "handoff_take_over", reqId: "r1", clientRequestId: "take", threadId: "t-main", requestId: "handoff:1" };
  const unsettle = (reqId: string, clientRequestId: string) => ({ type: "unsettle_thread", reqId, clientRequestId, threadId: "t-main" });
  send(take);
  send({ ...take, reqId: "r2" });
  send(unsettle("r3", "take"));
  send(unsettle("r4", "other-key"));
  send({ ...take, reqId: "r5", clientRequestId: "other-key" });
  send({ type: "resolve_request", reqId: "r6", clientRequestId: "resolve", threadId: "t-main", requestId: "handoff:1", outcome: "accept" });
  await tick();
  send({ ...take, reqId: "r7" });
  await tick();
  const results = new Map((received.filter((f) => f.type === "command_result") as Result[]).map((r) => [r.reqId, r]));
  for (const reqId of ["r1", "r2"]) {
    expect(results.get(reqId)!.error?.reason).toBe("not_available");
    expect(results.get(reqId)!.value?.deduped).toBeUndefined();
  }
  expect(results.get("r3")!.error?.reason).toBe("idempotency_conflict");
  expect(results.get("r4")!.ok).toBe(true);
  expect(results.get("r5")!.error?.reason).toBe("idempotency_conflict");
  expect(results.get("r6")!.ok).toBe(true);
  // Same key after the request closed: checked again, not replayed.
  expect(results.get("r7")!.error?.reason).toBe("request_not_found");
  host.close();
});

it("narrows hand-off targets with isKnownHandoffTarget", () => {
  const known = { kind: "browser", tabId: "tab-1" } as HandoffTarget;
  const desktop = { kind: "desktop", controlId: "control:1" } as HandoffTarget;
  const phone = { kind: "phone", deviceId: "00008110-001A" } as HandoffTarget;
  const mcpSignIn = { kind: "mcp_sign_in", server: "linear" } as HandoffTarget;
  const unknown = JSON.parse('{"kind":"kiosk","kioskId":"kiosk-1"}') as HandoffTarget;
  expect([isKnownHandoffTarget(known), isKnownHandoffTarget(desktop), isKnownHandoffTarget(phone), isKnownHandoffTarget(mcpSignIn), isKnownHandoffTarget(unknown)]).toEqual([true, true, true, true, false]);
  expect(JSON.parse(JSON.stringify(unknown))).toEqual({ kind: "kiosk", kioskId: "kiosk-1" });
});

it("exposes providers.providerHandoff on HostClient.watchProviderState and defaults safely to false", () => {
  class Scripted implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  }

  const transport = new Scripted();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();

  const states: ProviderFeedState[] = [];
  const stop = client.watchProviderState((s) => states.push(s));
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers");
  expect(sub).toBeDefined();
  expect(states.at(-1)?.providerHandoff).toBe(false);

  // Older host frame omits providerHandoff -> stays false.
  transport.emit({ type: "providers", subId: sub!.subId, providers: [] });
  expect(states.at(-1)).toMatchObject({ status: "live", providerHandoff: false });

  // Host advertising providerHandoff: true -> propagates true.
  transport.emit({ type: "providers", subId: sub!.subId, providers: [], providerHandoff: true });
  expect(states.at(-1)).toMatchObject({ status: "live", providerHandoff: true });

  // Refusal clears providerHandoff back to false.
  transport.emit({ type: "error", subId: sub!.subId, code: "not_available", message: "no providers module" });
  expect(states.at(-1)).toMatchObject({ status: "refused", providerHandoff: false });

  stop();
  client.close();
});
