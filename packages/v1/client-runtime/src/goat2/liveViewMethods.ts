// Phone live-view transport over GOAT 2 Pen WebSocket:
// - `subscribe_preview_frames` (`surface: "browser" | "desktop"`) -> `preview_frame` stream
// - `live_view_take_control` / `live_view_release_control` / `live_view_input`
// - unsolicited `live_view_control_changed` revocation stream
//
// Replaces GOAT 1's direct v1 server WS URL transport (`packages/v1/client-runtime/src/preview/serverBrowserStream.ts:276-481`)
// while keeping GOAT 1's WebView gesture, keyboard, IME, and PiP engine unchanged.
// Enforces phone capability gating (zero frames sent when the paired host does not advertise the capability)
// and exposes remote-thread detection so mobile UI enforces Privacy Rule 5 (masked until opened).
import type {
  LiveViewControlState,
  LiveViewInputAck,
  LiveViewInputEvent,
  PreviewFrameEvent,
  PreviewFrameSurface,
} from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { decodeRemoteMachineThreadId, wireThread } from "./remoteThreadIdentity.ts";
import type { Goat2Wire } from "./threadRegistry.ts";
import { Goat2CommandError, Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

export type {
  LiveViewControlState,
  LiveViewInputAck,
  LiveViewInputEvent,
  PreviewFrameEvent,
  PreviewFrameNoPicture,
  PreviewFrameSurface,
} from "@goat2/contracts-rs";

/** `phone_hello` capability gating desktop CUA `subscribe_preview_frames` on paired phones. */
export const GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES = "preview_frames" as const;
/** `phone_hello` capability gating browser `subscribe_preview_frames` on paired phones. */
export const GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES = "browser_preview_frames" as const;
/** `phone_hello` capability gating paired-person browser interactive takeover & input (`live_view_*`). */
export const GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL = "live_view_control" as const;
/** `phone_hello` capability gating paired-person admitted desktop app takeover & input (S3+S4-CUA). */
export const GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL =
  "desktop_live_view_control" as const;

export const GOAT2_LIVE_VIEW_METHODS = {
  subscribePreviewFrames: "goat2.liveView.subscribePreviewFrames",
  takeControl: "goat2.liveView.takeControl",
  releaseControl: "goat2.liveView.releaseControl",
  sendInput: "goat2.liveView.sendInput",
  subscribeControlChanged: "goat2.liveView.subscribeControlChanged",
  threadTarget: "goat2.liveView.threadTarget",
} as const;

type LiveViewWire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface SubscribeGoat2PreviewFramesInput {
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string;
  readonly bundleId?: string;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
}

export interface Goat2PreviewFrameUpdate {
  readonly threadId: string;
  readonly event: PreviewFrameEvent;
}

export interface Goat2LiveViewControlRequest {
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

export interface Goat2LiveViewControlChangedFilter {
  readonly threadId?: string;
  readonly surface?: PreviewFrameSurface;
}

export interface Goat2LiveViewThreadTarget {
  readonly isRemote: boolean;
  readonly rawThreadId: string;
  readonly machineName: string | null;
  readonly remotePreviewSupported: boolean | null;
}

const DEFAULT_PHONE_MAX_WIDTH = 720;
const DEFAULT_PHONE_INTERVAL_MS = 250;

export function isRemoteGoat2ThreadId(threadId: string): boolean {
  return decodeRemoteMachineThreadId(threadId) !== null;
}

export function resolveGoat2LiveViewThreadTarget(
  wire: Goat2Wire,
  threadId: string,
): Goat2LiveViewThreadTarget {
  const remote = decodeRemoteMachineThreadId(threadId);
  const fullWire = wire as unknown as LiveViewWire;
  const remotePreviewSupported = fullWire.remotePreview?.() ?? null;
  if (!remote) {
    return {
      isRemote: false,
      rawThreadId: threadId,
      machineName: null,
      remotePreviewSupported,
    };
  }
  const resolved = wireThread(threadId, wire);
  return {
    isRemote: true,
    rawThreadId: remote.threadId,
    machineName: resolved.machine?.name ?? remote.nodeId,
    remotePreviewSupported,
  };
}

function hasCapability(capabilities: ReadonlyArray<string>, cap: string): boolean {
  return capabilities.includes(cap);
}

function requiredPreviewCapability(surface: PreviewFrameSurface): string {
  return surface === "browser"
    ? GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES
    : GOAT2_PHONE_CAPABILITY_PREVIEW_FRAMES;
}

function requiredControlCapability(surface: PreviewFrameSurface): string {
  return surface === "desktop"
    ? GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL
    : GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL;
}

export function subscribeGoat2PreviewFrames(
  wire: Goat2Wire,
  input: SubscribeGoat2PreviewFramesInput,
): Stream.Stream<Goat2PreviewFrameUpdate, unknown> {
  const fullWire = wire as unknown as LiveViewWire;
  return Stream.unwrap(
    Effect.gen(function* () {
      const hello = yield* wire.hello;
      const needed = requiredPreviewCapability(input.surface);
      if (!hasCapability(hello.hello.capabilities, needed)) {
        return Stream.fail(
          new Goat2SubscriptionError({
            code: "not_available",
            message: "Live view is not enabled on this computer.",
          }),
        );
      }
      // For remote threads, wait once for host_status if it hasn't arrived yet so remotePreview
      // capability is known before scopeRemoteThreadCommand evaluates REMOTE_THREAD_OPS.
      if (isRemoteGoat2ThreadId(input.threadId) && fullWire.remotePreview?.() === null) {
        yield* wire.probe.pipe(Effect.ignore);
      }
      const maxWidth =
        typeof input.maxWidth === "number" && Number.isFinite(input.maxWidth)
          ? Math.max(16, Math.min(960, Math.round(input.maxWidth)))
          : DEFAULT_PHONE_MAX_WIDTH;
      const frameIntervalMs =
        typeof input.frameIntervalMs === "number" && Number.isFinite(input.frameIntervalMs)
          ? Math.max(100, Math.min(5000, Math.round(input.frameIntervalMs)))
          : DEFAULT_PHONE_INTERVAL_MS;
      return wire
        .subscribe({
          type: "subscribe_preview_frames",
          threadId: input.threadId,
          surface: input.surface,
          ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
          ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
          maxWidth,
          frameIntervalMs,
        })
        .pipe(
          Stream.filter(
            (frame): frame is Extract<typeof frame, { readonly type: "preview_frame" }> =>
              frame.type === "preview_frame",
          ),
          Stream.map(
            (frame): Goat2PreviewFrameUpdate => ({
              threadId: frame.threadId,
              event: frame.event,
            }),
          ),
        );
    }),
  );
}

export function takeGoat2LiveViewControl(
  wire: Goat2Wire,
  input: Goat2LiveViewControlRequest,
): Effect.Effect<LiveViewControlState, unknown> {
  const fullWire = wire as unknown as LiveViewWire;
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasCapability(hello.hello.capabilities, requiredControlCapability(input.surface))) {
      return yield* Effect.fail(
        new Goat2CommandError({
          code: "failed_precondition",
          reason: "not_available",
          message: "Interactive live-view control is not enabled on this computer.",
        }),
      );
    }
    if (isRemoteGoat2ThreadId(input.threadId) && fullWire.remotePreview?.() === null) {
      yield* wire.probe.pipe(Effect.ignore);
    }
    const value = yield* wire.command(
      {
        type: "live_view_take_control",
        threadId: input.threadId,
        surface: input.surface,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      },
      input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
    );
    const control = value?.liveViewControl;
    if (!control) {
      return yield* Effect.fail(
        new Goat2CommandError({
          code: "internal",
          reason: "no_answer",
          message: "The computer did not return live-view control state.",
        }),
      );
    }
    return control;
  });
}

export function releaseGoat2LiveViewControl(
  wire: Goat2Wire,
  input: Goat2LiveViewControlRequest,
): Effect.Effect<LiveViewControlState, unknown> {
  const fullWire = wire as unknown as LiveViewWire;
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasCapability(hello.hello.capabilities, requiredControlCapability(input.surface))) {
      return {
        threadId: decodeRemoteMachineThreadId(input.threadId)?.threadId ?? input.threadId,
        surface: input.surface,
        controller: "none" as const,
        canOperate: false,
        generation: 0,
      };
    }
    if (isRemoteGoat2ThreadId(input.threadId) && fullWire.remotePreview?.() === null) {
      yield* wire.probe.pipe(Effect.ignore);
    }
    const value = yield* wire.command(
      {
        type: "live_view_release_control",
        threadId: input.threadId,
        surface: input.surface,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      },
      input.clientRequestId !== undefined ? { clientRequestId: input.clientRequestId } : undefined,
    );
    return (
      value?.liveViewControl ?? {
        threadId: decodeRemoteMachineThreadId(input.threadId)?.threadId ?? input.threadId,
        surface: input.surface,
        controller: "none" as const,
        canOperate: false,
        generation: 0,
      }
    );
  });
}

export function sendGoat2LiveViewInput(
  wire: Goat2Wire,
  input: Goat2LiveViewInputRequest,
): Effect.Effect<LiveViewInputAck, unknown> {
  const fullWire = wire as unknown as LiveViewWire;
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    if (!hasCapability(hello.hello.capabilities, requiredControlCapability(input.surface))) {
      return yield* Effect.fail(
        new Goat2CommandError({
          code: "failed_precondition",
          reason: "not_available",
          message: "Interactive live-view input is not enabled on this computer.",
        }),
      );
    }
    if (isRemoteGoat2ThreadId(input.threadId) && fullWire.remotePreview?.() === null) {
      yield* wire.probe.pipe(Effect.ignore);
    }
    return yield* fullWire.liveViewInput({
      threadId: input.threadId,
      surface: input.surface,
      ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      event: input.event,
    });
  });
}

export function subscribeGoat2LiveViewControlChanged(
  wire: Goat2Wire,
  filter?: Goat2LiveViewControlChangedFilter,
): Stream.Stream<LiveViewControlState, unknown> {
  const fullWire = wire as unknown as LiveViewWire;
  const expectedThreadId =
    filter?.threadId !== undefined
      ? (decodeRemoteMachineThreadId(filter.threadId)?.threadId ?? filter.threadId)
      : undefined;
  return Stream.unwrap(
    Effect.gen(function* () {
      const hello = yield* wire.hello;
      const canWatchControl =
        filter?.surface !== undefined
          ? hasCapability(hello.hello.capabilities, requiredControlCapability(filter.surface))
          : hasCapability(hello.hello.capabilities, GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL) ||
            hasCapability(
              hello.hello.capabilities,
              GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL,
            );
      if (!canWatchControl) {
        return Stream.empty;
      }
      return fullWire.liveViewControlChanges.pipe(
        Stream.map((frame) => frame.control),
        Stream.filter((control) => {
          if (expectedThreadId !== undefined && control.threadId !== expectedThreadId) return false;
          if (filter?.surface !== undefined && control.surface !== filter.surface) return false;
          return true;
        }),
      );
    }),
  );
}

export const registerGoat2LiveViewMethods = () => ({
  [GOAT2_LIVE_VIEW_METHODS.subscribePreviewFrames]: (wire: Goat2Wire, input: unknown) =>
    subscribeGoat2PreviewFrames(wire, input as SubscribeGoat2PreviewFramesInput),
  [GOAT2_LIVE_VIEW_METHODS.takeControl]: (wire: Goat2Wire, input: unknown) =>
    takeGoat2LiveViewControl(wire, input as Goat2LiveViewControlRequest),
  [GOAT2_LIVE_VIEW_METHODS.releaseControl]: (wire: Goat2Wire, input: unknown) =>
    releaseGoat2LiveViewControl(wire, input as Goat2LiveViewControlRequest),
  [GOAT2_LIVE_VIEW_METHODS.sendInput]: (wire: Goat2Wire, input: unknown) =>
    sendGoat2LiveViewInput(wire, input as Goat2LiveViewInputRequest),
  [GOAT2_LIVE_VIEW_METHODS.subscribeControlChanged]: (wire: Goat2Wire, input: unknown) =>
    subscribeGoat2LiveViewControlChanged(
      wire,
      (input ?? undefined) as Goat2LiveViewControlChangedFilter | undefined,
    ),
  [GOAT2_LIVE_VIEW_METHODS.threadTarget]: (wire: Goat2Wire, input: unknown) =>
    Effect.gen(function* () {
      const raw = input as { readonly threadId: string };
      const fullWire = wire as unknown as LiveViewWire;
      if (isRemoteGoat2ThreadId(raw.threadId) && fullWire.remotePreview?.() === null) {
        yield* wire.probe.pipe(Effect.ignore);
      }
      return resolveGoat2LiveViewThreadTarget(wire, raw.threadId);
    }),
});
