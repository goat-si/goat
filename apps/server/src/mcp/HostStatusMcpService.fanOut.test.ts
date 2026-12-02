import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";

import {
  HOST_STATUS_CLIENT_REMOTE_WAIT_MS,
  HOST_STATUS_REMOTE_TIMEOUT_MS,
} from "./HostStatusMcpService.ts";
import { remoteOk, run, scope } from "./HostStatusMcpService.testkit.ts";

it.effect("an argument-less read asks at most four hosts at once and gives each 10 s", () =>
  Effect.gen(function* () {
    const hosts = Array.from(
      { length: 10 },
      (_, index) => `host-${String(index).padStart(2, "0")}`,
    );
    const started = yield* Queue.unbounded<string>();
    const asked: Array<string> = [];
    const { value } = yield* run(
      {
        hosts,
        // No host ever answers, so only the per-host deadline ends each read.
        hostCall: (call) =>
          Effect.sync(() => asked.push(call.host)).pipe(
            Effect.andThen(Queue.offer(started, call.host)),
            Effect.andThen(Effect.never),
          ),
      },
      (service) =>
        Effect.gen(function* () {
          const read = yield* Effect.forkChild(service.read(scope, {}));
          const waves: Array<number> = [];
          for (const size of [4, 4, 2]) {
            yield* Effect.forEach(Array.from({ length: size }), () => Queue.take(started));
            waves.push(asked.length);
            yield* TestClock.adjust(HOST_STATUS_REMOTE_TIMEOUT_MS);
          }
          return { result: yield* Fiber.join(read), waves };
        }),
    );
    expect(value._tag).toBe("Success");
    if (value._tag !== "Success") return;
    expect(value.success.waves).toEqual([4, 8, 10]);
    expect(value.success.result.hosts.map((host) => host.reachability)).toEqual([
      "ok",
      ...hosts.map(() => "unreachable"),
    ]);
    expect(value.success.result.hosts.at(-1)?.message).toBe("host-09 did not answer within 10s.");
  }),
);

it.effect(
  "readForClient with remoteWaitMs returns local status within 2s instead of blocking 10s+ on hanging SSH hosts",
  () =>
    Effect.gen(function* () {
      const hosts = ["hang-1", "hang-2", "hang-3", "hang-4", "hang-5"];
      const started = yield* Queue.unbounded<string>();
      const { value } = yield* run(
        {
          hosts,
          hostCall: (call) => Queue.offer(started, call.host).pipe(Effect.andThen(Effect.never)),
        },
        (service) =>
          Effect.gen(function* () {
            const read = yield* Effect.forkChild(
              service.readForClient({
                environmentId: EnvironmentId.make("host-status-client"),
                sessionId: "mobile",
                reachHosts: true,
                interactive: true,
              }),
            );
            for (let i = 0; i < hosts.length; i += 1) {
              yield* Queue.take(started);
            }
            yield* TestClock.adjust(HOST_STATUS_CLIENT_REMOTE_WAIT_MS);
            return yield* Fiber.join(read);
          }),
      );
      expect(value._tag).toBe("Success");
      if (value._tag !== "Success") return;
      expect(value.success.hosts[0]?.reachability).toBe("ok");
      expect(value.success.hosts.slice(1).map((host) => host.reachability)).toEqual(
        hosts.map(() => "unreachable"),
      );
    }),
);

it.effect(
  "readForClient without remoteWaitMs (fleet placement/health) still accepts a host answering in 3s",
  () =>
    Effect.gen(function* () {
      const { value } = yield* run(
        {
          hosts: ["slow-ok"],
          hostCall: () => Effect.sleep("3 seconds").pipe(Effect.as(remoteOk(1))),
        },
        (service) =>
          Effect.gen(function* () {
            const read = yield* Effect.forkChild(
              service.readForClient({
                environmentId: EnvironmentId.make("host-status-fleet"),
                sessionId: "fleet-placement",
                reachHosts: true,
              }),
            );
            yield* TestClock.adjust("3 seconds");
            return yield* Fiber.join(read);
          }),
      );
      expect(value._tag).toBe("Success");
      if (value._tag !== "Success") return;
      expect(value.success.hosts.map((host) => host.reachability)).toEqual(["ok", "ok"]);
    }),
);
