import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_LIVE_VIEW_METHODS,
  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
  GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL,
  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
  GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES,
  isRemoteGoat2ThreadId,
  registerGoat2LiveViewMethods,
  releaseGoat2LiveViewControl,
  resolveGoat2LiveViewThreadTarget,
  sendGoat2LiveViewInput,
  subscribeGoat2LiveViewControlChanged,
  subscribeGoat2PreviewFrames,
  takeGoat2LiveViewControl,
} from "./liveViewMethods.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const STATUS = {
  type: "host_status",
  pressure: { level: "normal" },
  disk: { totalBytes: 1, freeBytes: 1 },
  admission: { running: 0, starting: 0 },
};
const hello = (capabilities: string[]) => ({
  type: "phone_hello",
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
  environmentId: "machine",
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
});

describe("goat2 live-view methods (phone Pen bridge)", () => {
  it("registers all live-view methods on the goat2 session", () => {
    expect(Object.keys(registerGoat2LiveViewMethods())).toEqual(Object.values(GOAT2_LIVE_VIEW_METHODS));
    for (const name of Object.values(GOAT2_LIVE_VIEW_METHODS)) {
      expect(typeof goat2Methods[name]).toBe("function");
    }
  });

  it("sends zero frames when the paired host does not advertise browser_preview_frames or live_view_control", async () => {
    const h = makeHostDouble({
      hello: hello(["host_memory"]),
      subscriptions: { subscribe_host_status: [STATUS] },
    } as Parameters<typeof makeHostDouble>[0]);

    const outcome = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        const subErr = yield* subscribeGoat2PreviewFrames(wire, {
          threadId: "t-1",
          surface: "browser",
        }).pipe(Stream.runCollect, Effect.flip);
        const takeErr = yield* takeGoat2LiveViewControl(wire, {
          threadId: "t-1",
          surface: "browser",
        }).pipe(Effect.flip);
        const inputErr = yield* sendGoat2LiveViewInput(wire, {
          threadId: "t-1",
          surface: "browser",
          event: { type: "probe", x: 10, y: 20 },
        }).pipe(Effect.flip);
        const released = yield* releaseGoat2LiveViewControl(wire, {
          threadId: "t-1",
          surface: "browser",
        });
        return { subErr, takeErr, inputErr, released };
      }),
    );

    expect(outcome.subErr).toMatchObject({ code: "not_available" });
    expect(outcome.takeErr).toMatchObject({ reason: "not_available" });
    expect(outcome.inputErr).toMatchObject({ reason: "not_available" });
    expect(outcome.released).toMatchObject({ controller: "none", canOperate: false });
    expect(
      h.sent.some((f) =>
        [
          "subscribe_preview_frames",
          "live_view_take_control",
          "live_view_release_control",
          "live_view_input",
        ].includes(f.type),
      ),
    ).toBe(false);
  });

  it("streams local browser preview frames, unsubscribes on close, and runs take/probe/release + revocation", async () => {
    const h = makeHostDouble({
      hello: hello([
        GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
      ]),
      subscriptions: {
        subscribe_host_status: [STATUS],
        subscribe_preview_frames: [
          {
            type: "preview_frame",
            threadId: "t-local",
            event: {
              type: "frame",
              seq: 1,
              capturedAt: 1000,
              mime: "image/jpeg",
              width: 720,
              height: 450,
              viewportWidth: 1280,
              viewportHeight: 800,
              data: "AAAA",
            },
          },
          {
            type: "preview_frame",
            threadId: "t-local",
            event: { type: "unavailable", reason: "private" },
          },
        ],
      },
      liveViewInput: () => ({
        type: "command_result",
        ok: true,
        value: { liveViewInput: { editable: true } },
      }),
      command: (frame: Record<string, unknown>) => {
        if (frame.type === "live_view_take_control") {
          return {
            type: "command_result",
            ok: true,
            value: {
              liveViewControl: {
                threadId: "t-local",
                surface: "browser",
                tabId: "tab-1",
                controller: "you",
                canOperate: true,
                generation: 7,
                viewportWidth: 1280,
                viewportHeight: 800,
              },
            },
          };
        }
        if (frame.type === "live_view_release_control") {
          return {
            type: "command_result",
            ok: true,
            value: {
              liveViewControl: {
                threadId: "t-local",
                surface: "browser",
                tabId: "tab-1",
                controller: "agent",
                canOperate: true,
                generation: 8,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    } as Parameters<typeof makeHostDouble>[0]);

    const result = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        const frames = yield* subscribeGoat2PreviewFrames(wire, {
          threadId: "t-local",
          surface: "browser",
          maxWidth: 1400, // clamped to 960
          frameIntervalMs: 10, // clamped to 100
        }).pipe(Stream.take(2), Stream.runCollect);

        const controlStreamFiber = yield* Effect.forkChild(
          subscribeGoat2LiveViewControlChanged(wire, {
            threadId: "t-local",
            surface: "browser",
          }).pipe(Stream.take(1), Stream.runCollect),
        );
        yield* Effect.yieldNow;

        const taken = yield* takeGoat2LiveViewControl(wire, {
          threadId: "t-local",
          surface: "browser",
          tabId: "tab-1",
        });
        const ack = yield* sendGoat2LiveViewInput(wire, {
          threadId: "t-local",
          surface: "browser",
          tabId: "tab-1",
          event: { type: "probe", x: 120, y: 240 },
        });
        const released = yield* releaseGoat2LiveViewControl(wire, {
          threadId: "t-local",
          surface: "browser",
          tabId: "tab-1",
        });

        // Push unsolicited revocation broadcast from host (e.g., tab closed / local desktop took over).
        h.push({
          type: "live_view_control_changed",
          control: {
            threadId: "t-local",
            surface: "browser",
            tabId: "tab-1",
            controller: "none",
            canOperate: false,
            generation: 9,
          },
        });
        const revoked = yield* Fiber.join(controlStreamFiber);

        return {
          frames,
          taken,
          ack,
          released,
          revoked,
        };
      }),
    );

    expect(result.frames).toHaveLength(2);
    expect(result.frames[0]?.event).toMatchObject({ type: "frame", width: 720, height: 450 });
    expect(result.frames[1]?.event).toEqual({ type: "unavailable", reason: "private" });
    expect(result.taken).toMatchObject({
      controller: "you",
      viewportWidth: 1280,
      viewportHeight: 800,
    });
    expect(result.ack).toEqual({ editable: true });
    expect(result.released).toMatchObject({ controller: "agent", generation: 8 });
    expect(result.revoked).toHaveLength(1);
    expect(result.revoked[0]).toMatchObject({ controller: "none", canOperate: false, generation: 9 });

    const subFrame = h.sent.find((f) => f.type === "subscribe_preview_frames");
    expect(subFrame).toMatchObject({
      threadId: "t-local",
      surface: "browser",
      maxWidth: 960,
      frameIntervalMs: 100,
    });
    expect(h.sent.some((f) => f.type === "unsubscribe")).toBe(true);
  });

  it("routes remote-machine live view frames with machine ref when remotePreview is supported, and refuses when absent", async () => {
    const remoteId = encodeRemoteMachineThreadId("node-studio", "t-remote-1");
    expect(isRemoteGoat2ThreadId(remoteId)).toBe(true);
    expect(isRemoteGoat2ThreadId("t-local")).toBe(false);

    // 1. Host without host_status.remotePreview refuses remote live view before sending frames.
    const oldHost = makeHostDouble({
      hello: hello([
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
      ]),
      subscriptions: { subscribe_host_status: [STATUS] },
    } as Parameters<typeof makeHostDouble>[0]);

    const oldErr = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(oldHost.socket);
        yield* wire.hello;
        rememberRemoteMachine(wire, { nodeId: "node-studio", name: "Mac Studio" });
        return yield* subscribeGoat2PreviewFrames(wire, {
          threadId: remoteId,
          surface: "browser",
        }).pipe(Stream.runCollect, Effect.flip);
      }),
    );
    expect(oldErr).toMatchObject({ code: "remote_unsupported" });
    expect(oldHost.sent.some((f) => f.type === "subscribe_preview_frames")).toBe(false);

    // 2. Host with host_status.remotePreview=true rewrites remote threadId + attaches machine ref.
    const newHost = makeHostDouble({
      hello: hello([
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
      ]),
      subscriptions: {
        subscribe_host_status: [{ ...STATUS, remotePreview: true }],
        subscribe_preview_frames: [
          {
            type: "preview_frame",
            threadId: "t-remote-1",
            event: {
              type: "frame",
              seq: 1,
              capturedAt: 2000,
              mime: "image/jpeg",
              width: 640,
              height: 400,
              data: "BBBB",
            },
          },
        ],
      },
      liveViewInput: () => ({
        type: "command_result",
        ok: true,
        value: { liveViewInput: { editable: false } },
      }),
      command: (frame: Record<string, unknown>) => {
        if (frame.type === "live_view_take_control") {
          return {
            type: "command_result",
            ok: true,
            value: {
              liveViewControl: {
                threadId: "t-remote-1",
                surface: "browser",
                controller: "you",
                canOperate: true,
                generation: 1,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    } as Parameters<typeof makeHostDouble>[0]);

    const remoteRes = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(newHost.socket);
        yield* wire.hello;
        rememberRemoteMachine(wire, { nodeId: "node-studio", name: "Mac Studio" });
        const frames = yield* subscribeGoat2PreviewFrames(wire, {
          threadId: remoteId,
          surface: "browser",
        }).pipe(Stream.take(1), Stream.runCollect);
        const target = resolveGoat2LiveViewThreadTarget(wire, remoteId);
        const taken = yield* takeGoat2LiveViewControl(wire, {
          threadId: remoteId,
          surface: "browser",
        });
        const ack = yield* sendGoat2LiveViewInput(wire, {
          threadId: remoteId,
          surface: "browser",
          event: { type: "probe", x: 5, y: 6 },
        });
        return { frames, target, taken, ack };
      }),
    );

    expect(remoteRes.target).toEqual({
      isRemote: true,
      rawThreadId: "t-remote-1",
      machineName: "Mac Studio",
      remotePreviewSupported: true,
    });
    expect(remoteRes.frames).toHaveLength(1);
    expect(remoteRes.taken.controller).toBe("you");
    expect(remoteRes.ack).toEqual({ editable: false });
    expect(newHost.sent.find((f) => f.type === "subscribe_preview_frames")).toMatchObject({
      threadId: "t-remote-1",
      machine: { nodeId: "node-studio", name: "Mac Studio" },
      surface: "browser",
    });
    expect(newHost.sent.find((f) => f.type === "live_view_take_control")).toMatchObject({
      threadId: "t-remote-1",
      machine: { nodeId: "node-studio", name: "Mac Studio" },
    });
    expect(newHost.sent.find((f) => f.type === "live_view_input")).toMatchObject({
      threadId: "t-remote-1",
      machine: { nodeId: "node-studio", name: "Mac Studio" },
    });
  });

  it("gates desktop takeover & input strictly behind desktop_live_view_control (S3+S4-CUA)", async () => {
    // 1. Host with only browser live_view_control sends ZERO desktop control wire frames.
    const browserOnly = makeHostDouble({
      hello: hello([
        GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
      ]),
    });
    const blocked = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(browserOnly.socket);
        yield* wire.hello;
        return yield* takeGoat2LiveViewControl(wire, {
          threadId: "t-desktop",
          surface: "desktop",
        }).pipe(Effect.flip);
      }),
    );
    expect(blocked).toMatchObject({ reason: "not_available" });
    expect(browserOnly.sent.some((f) => f.type === "live_view_take_control")).toBe(false);

    // 2. Host advertising desktop_live_view_control sends desktop take/input/release cleanly.
    const desktopHost = makeHostDouble({
      hello: hello([
        GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES,
        GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL,
      ]),
      liveViewInput: () => ({
        type: "command_result",
        ok: true,
        value: { liveViewInput: { editable: true } },
      }),
      command: (frame: Record<string, unknown>) => {
        if (frame.type === "live_view_take_control") {
          return {
            type: "command_result",
            ok: true,
            value: {
              liveViewControl: {
                threadId: "t-desktop",
                surface: "desktop",
                controller: "you",
                canOperate: true,
                generation: 2,
                viewportWidth: 800,
                viewportHeight: 600,
              },
            },
          };
        }
        return {
          type: "command_result",
          ok: true,
          value: {
            liveViewControl: {
              threadId: "t-desktop",
              surface: "desktop",
              controller: "none",
              canOperate: true,
              generation: 3,
            },
          },
        };
      },
    } as Parameters<typeof makeHostDouble>[0]);

    const res = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(desktopHost.socket);
        yield* wire.hello;
        const taken = yield* takeGoat2LiveViewControl(wire, {
          threadId: "t-desktop",
          surface: "desktop",
        });
        const ack = yield* sendGoat2LiveViewInput(wire, {
          threadId: "t-desktop",
          surface: "desktop",
          event: { type: "probe", x: 100, y: 200 },
        });
        const released = yield* releaseGoat2LiveViewControl(wire, {
          threadId: "t-desktop",
          surface: "desktop",
        });
        return { taken, ack, released };
      }),
    );

    expect(res.taken).toMatchObject({ surface: "desktop", controller: "you", viewportWidth: 800 });
    expect(res.ack).toEqual({ editable: true });
    expect(res.released).toMatchObject({ surface: "desktop", controller: "none" });
    expect(desktopHost.sent.find((f) => f.type === "live_view_take_control")).toMatchObject({
      threadId: "t-desktop",
      surface: "desktop",
    });
  });
});
