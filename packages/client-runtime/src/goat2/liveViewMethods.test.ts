import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import {
  GOAT2_LIVE_VIEW_INPUT_METHOD,
  GOAT2_LIVE_VIEW_NAVIGATE_METHOD,
  GOAT2_LIVE_VIEW_RELEASE_CONTROL_METHOD,
  GOAT2_LIVE_VIEW_TAKE_CONTROL_METHOD,
  GOAT2_SUBSCRIBE_LIVE_VIEW_CONTROL_METHOD,
  GOAT2_SUBSCRIBE_PREVIEW_FRAMES_METHOD,
  navigateGoat2LiveView,
  releaseGoat2LiveViewControl,
  sendGoat2LiveViewInput,
  subscribeGoat2LiveViewControl,
  subscribeGoat2PreviewFrames,
  takeGoat2LiveViewControl,
} from "./liveViewMethods.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import {
  goat2Methods,
  resumeGoat2ComputerUse,
  stopGoat2ComputerUse,
} from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { Goat2CommandError, makeGoat2Wire } from "./wire.ts";

describe("liveViewMethods and remote CUA stop/resume forwarding (X-P0-2 & C-P0-1)", () => {
  it("registers all 5 live-view methods on goat2Methods", () => {
    expect(typeof goat2Methods[GOAT2_SUBSCRIBE_PREVIEW_FRAMES_METHOD]).toBe("function");
    expect(typeof goat2Methods[GOAT2_LIVE_VIEW_TAKE_CONTROL_METHOD]).toBe("function");
    expect(typeof goat2Methods[GOAT2_LIVE_VIEW_RELEASE_CONTROL_METHOD]).toBe("function");
    expect(typeof goat2Methods[GOAT2_LIVE_VIEW_INPUT_METHOD]).toBe("function");
    expect(typeof goat2Methods[GOAT2_SUBSCRIBE_LIVE_VIEW_CONTROL_METHOD]).toBe("function");
  });

  it("sends live_view_navigate for a browser tab and returns the lease the host granted", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "live_view_navigate"
          ? {
              type: "command_result",
              ok: true,
              value: {
                liveViewControl: {
                  threadId: frame.threadId,
                  surface: "browser",
                  tabId: frame.tabId ?? "tab-new",
                  controller: "you",
                  canOperate: true,
                  generation: 4,
                },
              },
            }
          : undefined,
    });
    expect(typeof goat2Methods[GOAT2_LIVE_VIEW_NAVIGATE_METHOD]).toBe("function");
    const control = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return yield* navigateGoat2LiveView(wire, {
            threadId: "t-1",
            tabId: "tab-9",
            url: "https://example.com/",
          });
        }),
      ),
    );
    expect(control).toMatchObject({ controller: "you", tabId: "tab-9", generation: 4 });
    const sent = host.sent.find((f) => f.type === "live_view_navigate");
    expect(sent).toMatchObject({ threadId: "t-1", tabId: "tab-9", url: "https://example.com/" });
    expect(sent).not.toHaveProperty("openNewTab");
    expect(typeof sent?.clientRequestId).toBe("string");
  });

  it("streams subscribe_preview_frames (surface=browser & tabId), take/release control, live_view_input, and unsolicited live_view_control_changed", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "live_view_take_control") {
          return {
            type: "command_result",
            ok: true,
            value: {
              liveViewControl: {
                threadId: frame.threadId,
                surface: frame.surface,
                ...(frame.tabId ? { tabId: frame.tabId } : {}),
                controller: "you",
                canOperate: true,
                generation: 1,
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
                threadId: frame.threadId,
                surface: frame.surface,
                ...(frame.tabId ? { tabId: frame.tabId } : {}),
                controller: "agent",
                canOperate: false,
                generation: 2,
              },
            },
          };
        }
        return undefined;
      },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_preview_frames") {
          push({
            type: "preview_frame",
            subId: frame.subId,
            threadId: frame.threadId,
            event: {
              type: "frame",
              seq: 1,
              width: 640,
              height: 400,
              viewportWidth: 1280,
              viewportHeight: 800,
              mime: "image/jpeg",
              data: "AAECAw==",
            },
          });
        }
        if (frame.type === "live_view_input") {
          push({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: { liveViewInput: { editable: true } },
          });
        }
      },
    });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const frame = yield* subscribeGoat2PreviewFrames(wire, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-9",
            maxWidth: 640,
            frameIntervalMs: 200,
          }).pipe(Stream.take(1), Stream.runCollect);

          const taken = yield* takeGoat2LiveViewControl(wire, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-9",
          });
          const inputAck = yield* sendGoat2LiveViewInput(wire, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-9",
            event: { type: "probe", x: 100, y: 200 },
          });

          const controlFiber = yield* subscribeGoat2LiveViewControl(wire, {
            threadId: "t-1",
            surface: "browser",
          }).pipe(Stream.take(1), Stream.runCollect, Effect.forkChild);
          yield* Effect.yieldNow;
          host.push({
            type: "live_view_control_changed",
            control: {
              threadId: "t-other",
              surface: "browser",
              controller: "agent",
              canOperate: false,
              generation: 1,
            },
          });
          host.push({
            type: "live_view_control_changed",
            control: {
              threadId: "t-1",
              surface: "browser",
              tabId: "tab-9",
              controller: "agent",
              canOperate: false,
              generation: 3,
            },
          });
          const pushedControl = yield* Fiber.join(controlFiber);

          const released = yield* releaseGoat2LiveViewControl(wire, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-9",
          });

          return {
            frame,
            taken,
            inputAck,
            pushedControl,
            released,
          };
        }),
      ),
    );

    expect(outcome.frame).toHaveLength(1);
    expect(outcome.frame[0]).toMatchObject({ type: "frame", seq: 1, data: "AAECAw==" });
    expect(outcome.taken).toMatchObject({ controller: "you", canOperate: true, generation: 1 });
    expect(outcome.inputAck).toEqual({ editable: true });
    expect(outcome.pushedControl).toEqual([
      {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-9",
        controller: "agent",
        canOperate: false,
        generation: 3,
      },
    ]);
    expect(outcome.released).toMatchObject({ controller: "agent", canOperate: false, generation: 2 });

    expect(host.sent.find((f) => f.type === "subscribe_preview_frames")).toMatchObject({
      threadId: "t-1",
      surface: "browser",
      tabId: "tab-9",
      maxWidth: 640,
      frameIntervalMs: 200,
    });
    expect(host.sent.find((f) => f.type === "live_view_input")).toMatchObject({
      threadId: "t-1",
      surface: "browser",
      tabId: "tab-9",
      event: { type: "probe", x: 100, y: 200 },
    });
  });

  it("gates remote live-view frames on host_status.remotePreview and forwards machine when supported", async () => {
    const host = makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "live_view_input") {
          push({
            type: "command_result",
            reqId: frame.reqId,
            ok: true,
            value: { liveViewInput: { editable: false } },
          });
        }
      },
    });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          rememberRemoteMachine(wire, { nodeId: "peer-1", name: "Mac mini" });
          const remoteTid = encodeRemoteMachineThreadId("peer-1", "t-remote");

          // Before host_status.remotePreview: refused locally without sending.
          const refused = yield* Effect.flip(
            sendGoat2LiveViewInput(wire, {
              threadId: remoteTid,
              surface: "browser",
              event: { type: "reload" },
            }),
          );

          // After host_status.remotePreview=true: forwarded with decoded threadId + machine.
          host.push({ type: "host_status", remotePreview: true });
          const ack = yield* sendGoat2LiveViewInput(wire, {
            threadId: remoteTid,
            surface: "browser",
            event: { type: "reload" },
          });
          return { refused, ack };
        }),
      ),
    );

    expect(outcome.refused).toBeInstanceOf(Goat2CommandError);
    expect(outcome.ack).toEqual({ editable: false });
    expect(host.sent.find((f) => f.type === "live_view_input")).toMatchObject({
      threadId: "t-remote",
      machine: { nodeId: "peer-1", name: "Mac mini" },
      surface: "browser",
      event: { type: "reload" },
    });
  });

  it("forwards machine on stop_computer_use and resume_computer_use for remote threads while omitting it for local threads", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "stop_computer_use" || frame.type === "resume_computer_use") {
          return { type: "command_result", ok: true, value: {} };
        }
        return undefined;
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          rememberRemoteMachine(wire, { nodeId: "peer-mac", name: "Mac Studio" });
          const remoteTid = encodeRemoteMachineThreadId("peer-mac", "t-9");

          yield* stopGoat2ComputerUse(wire, { reason: "Local stop" });
          yield* stopGoat2ComputerUse(wire, { threadId: remoteTid, reason: "Remote stop" });
          yield* resumeGoat2ComputerUse(wire, {
            machine: { nodeId: "peer-mac", name: "Mac Studio" },
          });
        }),
      ),
    );

    const stops = host.sent.filter((f) => f.type === "stop_computer_use");
    expect(stops).toHaveLength(2);
    expect("machine" in (stops[0] as Record<string, unknown>)).toBe(false);
    expect(stops[1]).toMatchObject({
      type: "stop_computer_use",
      reason: "Remote stop",
      machine: { nodeId: "peer-mac", name: "Mac Studio" },
    });
    const resumes = host.sent.filter((f) => f.type === "resume_computer_use");
    expect(resumes[0]).toMatchObject({
      type: "resume_computer_use",
      machine: { nodeId: "peer-mac", name: "Mac Studio" },
    });
  });

  it("drops control events missing tabId on a tab-scoped live-view control subscription (R4B-P2-3)", async () => {
    const host = makeHostDouble();
    const collected = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const fiber = yield* subscribeGoat2LiveViewControl(wire, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-9",
          }).pipe(Stream.take(1), Stream.runCollect, Effect.forkChild);
          yield* Effect.yieldNow;
          // Missing tabId must NOT pass through a tab-scoped subscription.
          host.push({
            type: "live_view_control_changed",
            control: {
              threadId: "t-1",
              surface: "browser",
              controller: "you",
              canOperate: true,
              generation: 1,
            },
          });
          // Different tabId must NOT pass through either.
          host.push({
            type: "live_view_control_changed",
            control: {
              threadId: "t-1",
              surface: "browser",
              tabId: "tab-other",
              controller: "you",
              canOperate: true,
              generation: 2,
            },
          });
          // Matching tabId passes through.
          host.push({
            type: "live_view_control_changed",
            control: {
              threadId: "t-1",
              surface: "browser",
              tabId: "tab-9",
              controller: "agent",
              canOperate: false,
              generation: 3,
            },
          });
          return yield* Fiber.join(fiber);
        }),
      ),
    );

    expect(collected).toEqual([
      {
        threadId: "t-1",
        surface: "browser",
        tabId: "tab-9",
        controller: "agent",
        canOperate: false,
        generation: 3,
      },
    ]);
  });
});
