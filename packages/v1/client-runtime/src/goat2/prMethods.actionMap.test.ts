import { EnvironmentId, WS_METHODS } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { isUnknownRequestTagError } from "../hubNodes.ts";
import { goat2Methods, makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

// What a paired phone can do with a pull request on a GOAT 2 host. The host serves only
// pull_request_list / pull_request_get / thread_pull_request / subscribe_pull_request /
// forge_providers to phones (crates/goat2-host/src/ws/phone.rs), so every other v1 method is
// unsupported until the host gains it (docs/backlog/P1.md "Phone PR screens").
const SERVED = {
  "pullRequests.list": "pull_request_list",
  "pullRequests.filterOptions": "pull_request_list",
  "pullRequests.summary": "pull_request_get",
  "pullRequests.detail": "pull_request_get",
  "pullRequests.preview": "pull_request_get",
  "pullRequests.checks": "pull_request_get",
  "pullRequests.invalidate": "refresh flag on the next pull_request_get",
  "pullRequests.subscribeRefreshes": "subscribe_pull_request_refreshes",
} as const;

const prMethods = Object.values(WS_METHODS).filter((method) => method.startsWith("pullRequests."));
const unsupported = prMethods.filter((method) => !(method in SERVED));

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

describe("phone pull request actions on a GOAT 2 host", () => {
  it("serves exactly the reads the host offers phones", () => {
    const registered = prMethods.filter((method) => method in goat2Methods).toSorted();
    expect(registered).toEqual(Object.keys(SERVED).toSorted());
    expect(unsupported.length).toBeGreaterThan(0);
  });

  it("fails every other pull request method with the unknown-method error the phone screens detect", async () => {
    const failures = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({ command: () => undefined });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const client = session.client as unknown as Record<
            string,
            (input: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>
          >;
          const results: Array<{ method: string; detected: boolean; message: string }> = [];
          for (const method of unsupported) {
            const call = client[method]!({});
            const effect = Stream.isStream(call) ? Stream.runDrain(call) : call;
            const error = yield* Effect.flip(effect);
            results.push({
              method,
              detected: isUnknownRequestTagError(error, method),
              message: (error as Error).message,
            });
          }
          return results;
        }),
      ),
    );
    for (const failure of failures) {
      expect(failure.detected, failure.method).toBe(true);
      expect(failure.message).toContain(`Method "${failure.method}" is not supported by this host`);
    }
    expect(failures.map((failure) => failure.method).toSorted()).toEqual(unsupported.toSorted());
  });
});
