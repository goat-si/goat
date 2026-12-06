import type {
  LiveViewControlState,
  LiveViewInputAck,
  LiveViewInputEvent,
  PreviewFrameEvent,
  PreviewFrameSurface,
} from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { HostFrame } from "./frames.ts";
import { wireThread } from "./remoteThreadIdentity.ts";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export const GOAT2_SUBSCRIBE_PREVIEW_FRAMES_METHOD = "goat2.subscribePreviewFrames" as const;
export const GOAT2_LIVE_VIEW_TAKE_CONTROL_METHOD = "goat2.liveViewTakeControl" as const;
export const GOAT2_LIVE_VIEW_RELEASE_CONTROL_METHOD = "goat2.liveViewReleaseControl" as const;
export const GOAT2_LIVE_VIEW_INPUT_METHOD = "goat2.liveViewInput" as const;
export const GOAT2_SUBSCRIBE_LIVE_VIEW_CONTROL_METHOD = "goat2.subscribeLiveViewControl" as const;

export interface SubscribeGoat2PreviewFramesInput {
  readonly threadId: string;
  readonly surface?: PreviewFrameSurface;
  readonly tabId?: string;
  readonly bundleId?: string;
  readonly target?: string;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
}

export interface Goat2LiveViewControlInput {
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string;
  readonly clientRequestId?: string;
}

export interface Goat2LiveViewInputRequest {
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string;
  readonly event: LiveViewInputEvent;
}

export interface SubscribeGoat2LiveViewControlInput {
  readonly threadId?: string;
  readonly surface?: PreviewFrameSurface;
  readonly tabId?: string;
}

export function subscribeGoat2PreviewFrames(
  wire: Wire,
  input: SubscribeGoat2PreviewFramesInput,
): Stream.Stream<PreviewFrameEvent, unknown> {
  return wire
    .subscribe({
      type: "subscribe_preview_frames",
      threadId: input.threadId,
      ...(input.surface !== undefined ? { surface: input.surface } : {}),
      ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
      ...(input.target !== undefined ? { target: input.target } : {}),
      ...(input.maxWidth !== undefined ? { maxWidth: input.maxWidth } : {}),
      ...(input.frameIntervalMs !== undefined ? { frameIntervalMs: input.frameIntervalMs } : {}),
    })
    .pipe(
      Stream.filter(
        (frame): frame is Extract<HostFrame, { type: "preview_frame" }> =>
          frame.type === "preview_frame",
      ),
      Stream.map((frame) => frame.event),
    );
}

export function takeGoat2LiveViewControl(
  wire: Wire,
  input: Goat2LiveViewControlInput,
): Effect.Effect<LiveViewControlState | null, unknown> {
  return wire
    .command(
      {
        type: "live_view_take_control",
        threadId: input.threadId,
        surface: input.surface,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      },
      input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
    )
    .pipe(Effect.map((value) => value?.liveViewControl ?? null));
}

export function releaseGoat2LiveViewControl(
  wire: Wire,
  input: Goat2LiveViewControlInput,
): Effect.Effect<LiveViewControlState | null, unknown> {
  return wire
    .command(
      {
        type: "live_view_release_control",
        threadId: input.threadId,
        surface: input.surface,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      },
      input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
    )
    .pipe(Effect.map((value) => value?.liveViewControl ?? null));
}

export function sendGoat2LiveViewInput(
  wire: Wire,
  input: Goat2LiveViewInputRequest,
): Effect.Effect<LiveViewInputAck | null, unknown> {
  return wire.liveViewInput({
    threadId: input.threadId,
    surface: input.surface,
    ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
    event: input.event,
  });
}

export function subscribeGoat2LiveViewControl(
  wire: Wire,
  input: SubscribeGoat2LiveViewControlInput = {},
): Stream.Stream<LiveViewControlState, unknown> {
  const expectedThreadId =
    input.threadId !== undefined ? wireThread(input.threadId, wire).threadId : undefined;
  return wire.liveViewControlChanges.pipe(
    Stream.map((frame) => frame.control),
    Stream.filter((control) => {
      if (expectedThreadId !== undefined && control.threadId !== expectedThreadId) return false;
      if (input.surface !== undefined && control.surface !== input.surface) return false;
      if (input.tabId !== undefined && control.tabId !== undefined && control.tabId !== input.tabId) {
        return false;
      }
      return true;
    }),
  );
}

export const registerGoat2LiveViewMethods = () => ({
  [GOAT2_SUBSCRIBE_PREVIEW_FRAMES_METHOD]: (wire: Wire, input: unknown) =>
    subscribeGoat2PreviewFrames(wire, input as SubscribeGoat2PreviewFramesInput),
  [GOAT2_LIVE_VIEW_TAKE_CONTROL_METHOD]: (wire: Wire, input: unknown) =>
    takeGoat2LiveViewControl(wire, input as Goat2LiveViewControlInput),
  [GOAT2_LIVE_VIEW_RELEASE_CONTROL_METHOD]: (wire: Wire, input: unknown) =>
    releaseGoat2LiveViewControl(wire, input as Goat2LiveViewControlInput),
  [GOAT2_LIVE_VIEW_INPUT_METHOD]: (wire: Wire, input: unknown) =>
    sendGoat2LiveViewInput(wire, input as Goat2LiveViewInputRequest),
  [GOAT2_SUBSCRIBE_LIVE_VIEW_CONTROL_METHOD]: (wire: Wire, input: unknown) =>
    subscribeGoat2LiveViewControl(wire, (input ?? {}) as SubscribeGoat2LiveViewControlInput),
});
