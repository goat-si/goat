// Part 8 TS-4: the phone keeps the paired host's direct connections status (host_status.lanConnections) for its
// machine settings; it reads it, it never writes it (update_settings stays local UI only on the host).
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import { GOAT2_LAN_CONNECTIONS_METHOD, registerGoat2MachineMethods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const STATUS = { type: "host_status", pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 } };

function host(lanConnections?: unknown) {
  return makeHostDouble({
    subscriptions: { subscribe_host_status: [{ ...STATUS, ...(lanConnections === undefined ? {} : { lanConnections }) }] },
  } as Parameters<typeof makeHostDouble>[0]);
}

const readAfterStatus = (h: ReturnType<typeof host>) =>
  run(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const before = wire.lanConnections();
      yield* wire.subscribe({ type: "subscribe_host_status" }).pipe(Stream.take(1), Stream.runDrain);
      const method = registerGoat2MachineMethods()[GOAT2_LAN_CONNECTIONS_METHOD];
      return { before, after: yield* method(wire) };
    }),
  );

describe("goat2 lanConnections (Part 8 TS-4)", () => {
  it("is unknown before a status, then the host's direct mode and notes", async () => {
    const lan = { enabled: true, setting: false, mode: "tailnet", direct: "100.64.0.1:47021", reason: "relayless" };
    const { before, after } = await readAfterStatus(host(lan));
    expect(before).toEqual({ known: false });
    expect(after).toEqual({ known: true, lan });
  });

  it("says a host without the switch reports none", async () => {
    const { after } = await readAfterStatus(host());
    expect(after).toEqual({ known: true, lan: null });
  });
});
