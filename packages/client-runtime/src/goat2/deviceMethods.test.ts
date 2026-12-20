import { describe, expect, it } from "@effect/vitest";
import {
  DeviceHostId,
  DeviceHostUnavailableError,
  DeviceId,
  DeviceNotFoundError,
  EnvironmentId,
  ThreadId,
  WS_METHODS,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import {
  bindGoat2DeviceHttpContext,
  closeGoat2Device,
  listGoat2Devices,
  openGoat2Device,
  shutdownGoat2Device,
  subscribeGoat2DeviceState,
} from "./deviceMethods.ts";
import { Goat2MachineIdentity } from "./machineIdentity.ts";
import { goat2Methods, makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const SAMPLE_STATE = {
  hosts: [
    {
      id: "local",
      kind: "local",
      label: "This machine",
      platforms: [
        { platform: "ios", available: true },
        { platform: "android", available: true },
      ],
      hubInstalled: true,
      agentDeviceInstalled: true,
    },
  ],
  hostStatus: "ready",
  hostStatuses: { local: { status: "ready" } },
  devices: [
    {
      hostId: "local",
      id: "00008110-0011223344556677",
      platform: "ios",
      name: "Jun iPhone",
      version: "iOS 18.2",
      booted: true,
      physical: true,
    },
  ],
  sessions: [
    {
      threadId: "thread-1",
      hostId: "local",
      deviceId: "00008110-0011223344556677",
      platform: "ios",
      openedAt: "2026-12-06T12:00:00.000Z",
    },
  ],
  onboardingCompleted: true,
  agentAccessEnabled: true,
  hubBasePath: "/api/device-hub",
  revision: 3,
};

describe("deviceMethods (C-F02)", () => {
  it("keeps the opt-in Phone Use guard flags the host reports on device state", async () => {
    const fetchImpl: typeof fetch = async () =>
      new Response(JSON.stringify({ ...SAMPLE_STATE, blockSensitiveApps: true, phoneSecureScreenCurtain: true }), { status: 200 });
    const host = makeHostDouble();
    const listed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          bindGoat2DeviceHttpContext(wire, {
            httpBaseUrl: "http://127.0.0.1:41234/",
            httpAuthorization: { _tag: "Bearer", token: "secret-token" },
            fetchImpl,
          });
          return yield* listGoat2Devices(wire, {});
        }),
      ),
    );
    expect(listed).toMatchObject({ blockSensitiveApps: true, phoneSecureScreenCurtain: true });
  });

  it("registers all device RPC methods on goat2Methods", () => {
    for (const method of [
      WS_METHODS.subscribeDeviceState,
      WS_METHODS.deviceList,
      WS_METHODS.deviceConfigure,
      WS_METHODS.deviceOpen,
      WS_METHODS.deviceClose,
      WS_METHODS.deviceShutdown,
      WS_METHODS.deviceDetail,
      WS_METHODS.deviceAction,
    ]) {
      expect(typeof goat2Methods[method], method).toBe("function");
    }
  });

  it("bridges /api/device/* HTTP endpoints with Bearer auth and decodes physical iOS/simulator state", async () => {
    const requests: Array<{ url: string; method: string; auth: string | null; body: unknown }> = [];
    const fetchImpl: typeof fetch = async (input, init) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      requests.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      if (url.endsWith("/api/device/state") || url.endsWith("/api/device/list")) {
        return new Response(JSON.stringify(SAMPLE_STATE), { status: 200 });
      }
      if (url.endsWith("/api/device/open")) {
        return new Response(JSON.stringify(SAMPLE_STATE.sessions[0]), { status: 200 });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const host = makeHostDouble();
    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          bindGoat2DeviceHttpContext(wire, {
            httpBaseUrl: "http://127.0.0.1:41234/",
            httpAuthorization: { _tag: "Bearer", token: "secret-token" },
            fetchImpl,
          });
          const subscribed = yield* subscribeGoat2DeviceState(wire).pipe(Stream.runCollect);
          const listed = yield* listGoat2Devices(wire, { inspectOnly: true, updateTool: "hub" });
          const opened = yield* openGoat2Device(wire, {
            threadId: ThreadId.make("thread-1"),
            hostId: DeviceHostId.make("local"),
            deviceId: DeviceId.make("00008110-0011223344556677"),
            platform: "ios",
          });
          yield* closeGoat2Device(wire, {
            threadId: ThreadId.make("thread-1"),
            deviceId: DeviceId.make("00008110-0011223344556677"),
          });
          yield* shutdownGoat2Device(wire, {
            hostId: DeviceHostId.make("local"),
            deviceId: DeviceId.make("sim-1"),
            platform: "ios",
          });
          return { subscribed, listed, opened };
        }),
      ),
    );

    expect(outcome.subscribed).toHaveLength(1);
    expect(outcome.subscribed[0]?.devices[0]?.physical).toBe(true);
    expect(outcome.listed.revision).toBe(3);
    expect(outcome.opened.deviceId).toBe("00008110-0011223344556677");
    expect(requests.map((r) => `${r.method} ${r.url}`)).toEqual([
      "GET http://127.0.0.1:41234/api/device/state",
      "POST http://127.0.0.1:41234/api/device/list",
      "POST http://127.0.0.1:41234/api/device/open",
      "POST http://127.0.0.1:41234/api/device/close",
      "POST http://127.0.0.1:41234/api/device/shutdown",
    ]);
    expect(requests.every((r) => r.auth === "Bearer secret-token")).toBe(true);
    expect(requests[1]?.body).toEqual({ inspectOnly: true, updateTool: "hub" });
  });

  it("returns structured DeviceHostUnavailableError / disabled state when /api/device/* is not mounted on phone tunnel yet", async () => {
    const host = makeHostDouble();
    const fetch404: typeof fetch = async () =>
      new Response(JSON.stringify({ error: "Not found" }), { status: 404 });
    const fetchDeviceNotFound: typeof fetch = async () =>
      new Response(JSON.stringify({ error: "Device sim-missing was not found" }), { status: 404 });

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          bindGoat2DeviceHttpContext(wire, {
            httpBaseUrl: "http://127.0.0.1:41234",
            httpAuthorization: null,
            fetchImpl: fetch404,
          });
          const fallbackState = yield* subscribeGoat2DeviceState(wire).pipe(Stream.runCollect);
          const listError = yield* Effect.flip(listGoat2Devices(wire, {}));

          bindGoat2DeviceHttpContext(wire, {
            httpBaseUrl: "http://127.0.0.1:41234",
            httpAuthorization: null,
            fetchImpl: fetchDeviceNotFound,
          });
          const missingErr = yield* Effect.flip(
            openGoat2Device(wire, {
              threadId: ThreadId.make("t-1"),
              deviceId: DeviceId.make("sim-missing"),
              platform: "ios",
            }),
          );
          return { fallbackState, listError, missingErr };
        }),
      ),
    );

    expect(result.fallbackState[0]?.hostStatus).toBe("disabled");
    expect(result.fallbackState[0]?.hostStatusDetail).toContain("Not found");
    expect(result.listError).toBeInstanceOf(DeviceHostUnavailableError);
    expect(result.missingErr).toBeInstanceOf(DeviceNotFoundError);
  });

  it("refuses raw globalThis.fetch on http://pen.invalid without fetchImpl and routes via Goat2MachineIdentity.fetchHttp when provided (R3B-P0-1)", async () => {
    const rawGlobalFetch = globalThis.fetch;
    let rawGlobalCalls = 0;
    globalThis.fetch = (async () => {
      rawGlobalCalls += 1;
      throw new Error("raw globalThis.fetch must not be called for pen.invalid");
    }) as typeof fetch;

    try {
      const host = makeHostDouble();
      const withoutFetch = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host.socket);
            bindGoat2DeviceHttpContext(wire, {
              httpBaseUrl: "http://pen.invalid",
              httpAuthorization: null,
            });
            const state = yield* subscribeGoat2DeviceState(wire).pipe(Stream.runCollect);
            const listErr = yield* Effect.flip(listGoat2Devices(wire, {}));
            return { state, listErr };
          }),
        ),
      );
      expect(rawGlobalCalls).toBe(0);
      expect(withoutFetch.state[0]?.hostStatus).toBe("disabled");
      expect(withoutFetch.listErr).toBeInstanceOf(DeviceHostUnavailableError);

      const penTarget = new Goat2PenConnectionTarget({
        environmentId: EnvironmentId.make("env-pen"),
        label: "Mac",
        connectionId: "pen-1",
        nodeId: "node-mac-1",
        noisePub: "pub-1",
        relays: [],
        phoneKeyRef: "key-1",
      });
      const prepared: PreparedConnection = {
        environmentId: EnvironmentId.make("env-pen"),
        label: "Mac",
        connectionId: "pen-1",
        target: penTarget,
        wsUrl: "wss://pen.invalid/ws",
        httpBaseUrl: "http://pen.invalid",
        httpAuthorization: { _tag: "Bearer", token: "pen-tok" },
        transport: "pen",
      } as unknown as PreparedConnection;
      const penCalls: Array<{ url: string; targetNodeId: string }> = [];
      const host2 = makeHostDouble();
      const sessionOutcome = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const session = yield* makeGoat2RpcSession(prepared, host2.socket, {
              recordIdentity: false,
              subscribeProvidersOnConnect: false,
            });
            return yield* (
              session.client as unknown as Record<string, (input: unknown) => Effect.Effect<unknown, unknown>>
            )[WS_METHODS.deviceList]!({});
          }).pipe(
            Effect.provideService(
              Goat2MachineIdentity,
              Goat2MachineIdentity.of({
                completeMachineIdentity: async () => {},
                noteMachineSession: async () => {},
                isBusyError: () => false,
                fetchHttp: async (input, _init, target) => {
                  penCalls.push({ url: String(input), targetNodeId: target.nodeId });
                  return new Response(JSON.stringify(SAMPLE_STATE), { status: 200 });
                },
              }),
            ),
          ),
        ),
      );
      expect(rawGlobalCalls).toBe(0);
      expect(penCalls).toEqual([
        { url: "http://pen.invalid/api/device/list", targetNodeId: "node-mac-1" },
      ]);
      expect((sessionOutcome as { revision: number }).revision).toBe(3);
    } finally {
      globalThis.fetch = rawGlobalFetch;
    }
  });
});
