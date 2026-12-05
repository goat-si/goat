// React Native Pen bridge for GOAT 2 live view (`subscribe_preview_frames` + `live_view_*`).
//
// Replaces GOAT 1's direct v1 server WS URL connection (`PreviewStreamWebView.tsx` +
// `serverBrowserStream.ts:276-481`) while preserving GOAT 1's WebView gesture, keyboard,
// IME, and PiP engine (`preview-stream.browser.ts`) untouched.
import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat/client-runtime/connection";
import {
  GOAT2_LIVE_VIEW_METHODS,
  type Goat2LiveViewThreadTarget,
  type Goat2PreviewFrameUpdate,
  type LiveViewControlState,
  type LiveViewInputAck,
  type LiveViewInputEvent,
  type PreviewFrameNoPicture,
  type PreviewFrameSurface,
} from "@goat/client-runtime/goat2/live-view";
import type {
  PreviewStreamControl,
  PreviewStreamInput,
} from "@goat/client-runtime/preview/server-browser-stream";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useCallback, useEffect, useRef, useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import { useAtomCommand } from "../../state/use-atom-command";
import type { PreviewStreamBridgePacket } from "./preview-stream-document";

export type { Goat2LiveViewThreadTarget };

type DynamicEffectClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;
type DynamicStreamClient = Record<
  string,
  ((payload?: unknown) => Stream.Stream<unknown, unknown>) | undefined
>;

export type Goat2LiveViewOverlayReason =
  | "connecting"
  | "streaming"
  | "private"
  | "paused"
  | "stopped"
  | "no_tab"
  | "disconnected"
  | "error";

export function mapLiveViewController(
  controller: LiveViewControlState["controller"],
): PreviewStreamControl["controller"] {
  switch (controller) {
    case "you":
      return "you";
    case "agent":
      return "agent";
    case "anotherViewer":
      return "another-viewer";
    default:
      return "unclaimed";
  }
}

export function mapUnavailableReason(
  reason: PreviewFrameNoPicture | string,
): Exclude<Goat2LiveViewOverlayReason, "connecting" | "streaming" | "disconnected" | "error"> {
  switch (reason) {
    case "private":
    case "excluded":
    case "locked":
      return "private";
    case "paused":
    case "user_in_control":
      return "paused";
    case "stopped":
    case "no_permission":
    case "not_granted":
    case "no_display":
      return "stopped";
    default:
      return "no_tab";
  }
}

function clampInt(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, Math.round(value)));
}

/**
 * Maps a GOAT 1 WebView `PreviewStreamInput` to a GOAT 2 contract `LiveViewInputEvent`.
 * Structurally rejects `navigate`, `resize`, `stopLoading`, and `dialog` (Privacy Rule 6:
 * phones never send URLs or navigate commands to browser live view).
 */
export function mapPreviewInputToLiveViewEvent(
  input: PreviewStreamInput,
): LiveViewInputEvent | null {
  switch (input.type) {
    case "mouse":
      return {
        type: "mouse",
        action: input.action,
        x: clampInt(input.x, -32_768, 32_768),
        y: clampInt(input.y, -32_768, 32_768),
        button: input.button,
        buttons: clampInt(input.buttons, 0, 31),
        clickCount: clampInt(input.clickCount, 0, 16),
        modifiers: clampInt(input.modifiers, 0, 15),
      };
    case "wheel":
      return {
        type: "wheel",
        x: clampInt(input.x, -32_768, 32_768),
        y: clampInt(input.y, -32_768, 32_768),
        deltaX: clampInt(input.deltaX, -32_768, 32_768),
        deltaY: clampInt(input.deltaY, -32_768, 32_768),
        modifiers: clampInt(input.modifiers, 0, 15),
      };
    case "key":
      return {
        type: "key",
        action: input.action,
        key: input.key,
        code: input.code,
        ...(typeof input.keyCode === "number" && Number.isFinite(input.keyCode)
          ? { keyCode: clampInt(input.keyCode, 0, 65_535) }
          : {}),
        ...(typeof input.text === "string" && input.text.length > 0 ? { text: input.text } : {}),
        modifiers: clampInt(input.modifiers, 0, 15),
      };
    case "text":
      if (input.text.length === 0) return null;
      return { type: "text", text: input.text };
    case "probe":
      return {
        type: "probe",
        x: clampInt(input.x, -32_768, 32_768),
        y: clampInt(input.y, -32_768, 32_768),
      };
    case "history":
      return {
        type: "history",
        direction: input.delta < 0 ? "back" : "forward",
      };
    case "reload":
      return { type: "reload" };
    default:
      return null;
  }
}

export const goat2LiveViewThreadTargetCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read live-view target",
  execute: Effect.fn("MobileLiveView.threadTarget")(function* (input: {
    readonly threadId: string;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return null as Goat2LiveViewThreadTarget | null;
    }
    const client = session.value.client as unknown as DynamicEffectClient;
    const method = client[GOAT2_LIVE_VIEW_METHODS.threadTarget];
    if (typeof method !== "function") {
      return null as Goat2LiveViewThreadTarget | null;
    }
    return (yield* method(input).pipe(
      Effect.catch(() => Effect.succeed(null)),
    )) as Goat2LiveViewThreadTarget | null;
  }),
});

export const goat2LiveViewTakeControlCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "take live-view control",
  execute: Effect.fn("MobileLiveView.takeControl")(function* (input: {
    readonly threadId: string;
    readonly surface: PreviewFrameSurface;
    readonly tabId?: string;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Disconnected from host."));
    }
    const client = session.value.client as unknown as DynamicEffectClient;
    const method = client[GOAT2_LIVE_VIEW_METHODS.takeControl];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Interactive live-view control is unavailable."));
    }
    return (yield* method(input)) as LiveViewControlState;
  }),
});

export const goat2LiveViewReleaseControlCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "release live-view control",
  execute: Effect.fn("MobileLiveView.releaseControl")(function* (input: {
    readonly threadId: string;
    readonly surface: PreviewFrameSurface;
    readonly tabId?: string;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return null as LiveViewControlState | null;
    }
    const client = session.value.client as unknown as DynamicEffectClient;
    const method = client[GOAT2_LIVE_VIEW_METHODS.releaseControl];
    if (typeof method !== "function") {
      return null as LiveViewControlState | null;
    }
    return (yield* method(input).pipe(
      Effect.catch(() => Effect.succeed(null)),
    )) as LiveViewControlState | null;
  }),
});

export const goat2LiveViewSendInputCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "send live-view input",
  execute: Effect.fn("MobileLiveView.sendInput")(function* (input: {
    readonly threadId: string;
    readonly surface: PreviewFrameSurface;
    readonly tabId?: string;
    readonly event: LiveViewInputEvent;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Disconnected from host."));
    }
    const client = session.value.client as unknown as DynamicEffectClient;
    const method = client[GOAT2_LIVE_VIEW_METHODS.sendInput];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Interactive live-view input is unavailable."));
    }
    return (yield* method(input)) as LiveViewInputAck;
  }),
});

type LiveStreamEvent =
  | { readonly kind: "update"; readonly update: Goat2PreviewFrameUpdate }
  | { readonly kind: "disconnected" }
  | { readonly kind: "error"; readonly message: string };

function formatStreamError(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) return error.message.trim();
  if (typeof error === "object" && error !== null && "message" in error) {
    const msg = (error as { readonly message?: unknown }).message;
    if (typeof msg === "string" && msg.trim().length > 0) return msg.trim();
  }
  return "Live view could not connect.";
}

export function useGoat2LiveViewThreadTarget(
  environmentId: EnvironmentId | null,
  threadId: string,
  enabled: boolean,
): Goat2LiveViewThreadTarget | null {
  const readTarget = useAtomCommand(goat2LiveViewThreadTargetCommand, { reportFailure: false });
  const readTargetRef = useRef(readTarget);
  const [target, setTarget] = useState<Goat2LiveViewThreadTarget | null>(null);

  useEffect(() => {
    readTargetRef.current = readTarget;
  });

  useEffect(() => {
    let cancelled = false;
    if (!enabled || environmentId === null) {
      setTarget(null);
      return;
    }
    void readTargetRef
      .current({ environmentId, input: { threadId } })
      .then((result) => {
        if (cancelled) return;
        setTarget(AsyncResult.isSuccess(result) ? result.value : null);
      })
      .catch(() => {
        if (!cancelled) setTarget(null);
      });
    return () => {
      cancelled = true;
    };
  }, [environmentId, threadId, enabled]);

  return target;
}

export interface UseGoat2LiveViewBridgeOptions {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string;
  /** True ONLY while visible, foregrounded, and (for remote threads) explicitly opened. */
  readonly active: boolean;
  /** True when the host advertises `live_view_control`. */
  readonly canOperate: boolean;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
  readonly onPacket: (packet: PreviewStreamBridgePacket) => void;
  readonly onDisconnected?: () => void;
}

export interface Goat2LiveViewBridgeState {
  readonly overlay: Goat2LiveViewOverlayReason;
  readonly errorDetail: string | null;
  readonly control: PreviewStreamControl;
  readonly controlPending: boolean;
  readonly handleBridgeInput: (input: PreviewStreamInput) => void;
  readonly takeControl: () => void;
  readonly releaseControl: () => void;
  readonly flushToWebView: () => void;
}

export function useGoat2LiveViewBridge(
  options: UseGoat2LiveViewBridgeOptions,
): Goat2LiveViewBridgeState {
  const {
    environmentId,
    threadId,
    surface,
    tabId,
    active,
    canOperate,
    maxWidth = 720,
    frameIntervalMs = 250,
  } = options;
  const takeCmd = useAtomCommand(goat2LiveViewTakeControlCommand, { reportFailure: false });
  const releaseCmd = useAtomCommand(goat2LiveViewReleaseControlCommand, { reportFailure: false });
  const inputCmd = useAtomCommand(goat2LiveViewSendInputCommand, { reportFailure: false });

  const onPacketRef = useRef(options.onPacket);
  const onDisconnectedRef = useRef(options.onDisconnected);
  const takeCmdRef = useRef(takeCmd);
  const releaseCmdRef = useRef(releaseCmd);
  const inputCmdRef = useRef(inputCmd);
  useEffect(() => {
    onPacketRef.current = options.onPacket;
    onDisconnectedRef.current = options.onDisconnected;
    takeCmdRef.current = takeCmd;
    releaseCmdRef.current = releaseCmd;
    inputCmdRef.current = inputCmd;
  });

  const [overlay, setOverlay] = useState<Goat2LiveViewOverlayReason>("connecting");
  const [errorDetail, setErrorDetail] = useState<string | null>(null);
  const [control, setControl] = useState<PreviewStreamControl>({
    controller: "unclaimed",
    canOperate,
    generation: 0,
    dialog: null,
  });
  const [controlPending, setControlPending] = useState(false);

  const controlRef = useRef<PreviewStreamControl>(control);
  const lastFrameRef = useRef<Extract<PreviewStreamBridgePacket, { type: "frame" }> | null>(null);
  const viewportRef = useRef<{ readonly width: number; readonly height: number } | null>(null);
  const activeTabIdRef = useRef<string | undefined>(tabId);

  useEffect(() => {
    activeTabIdRef.current = tabId;
  }, [tabId]);

  const publishControl = useCallback(
    (
      controller: PreviewStreamControl["controller"],
      allowOperate: boolean,
      generation = controlRef.current.generation,
      viewport?: { readonly width: number; readonly height: number },
    ) => {
      if (viewport && viewport.width > 0 && viewport.height > 0) {
        viewportRef.current = viewport;
      }
      const next: PreviewStreamControl = {
        controller,
        canOperate: allowOperate,
        generation,
        dialog: null,
      };
      controlRef.current = next;
      setControl(next);
      onPacketRef.current({
        type: "control",
        controller: next.controller,
        canOperate: next.canOperate,
        generation: next.generation,
        ...(viewportRef.current
          ? {
              viewportWidth: viewportRef.current.width,
              viewportHeight: viewportRef.current.height,
            }
          : {}),
      });
    },
    [],
  );

  // Keep `canOperate` synced when host capability changes while read-only.
  useEffect(() => {
    if (controlRef.current.canOperate !== canOperate) {
      publishControl(controlRef.current.controller, canOperate);
    }
  }, [canOperate, publishControl]);

  const releaseControl = useCallback(() => {
    const wasControlling = controlRef.current.controller === "you";
    publishControl("agent", canOperate);
    if (!wasControlling) return;
    setControlPending(true);
    void releaseCmdRef
      .current({
        environmentId,
        input: {
          threadId,
          surface,
          ...(activeTabIdRef.current !== undefined ? { tabId: activeTabIdRef.current } : {}),
        },
      })
      .then((result) => {
        if (AsyncResult.isSuccess(result) && result.value) {
          const state = result.value;
          publishControl(
            mapLiveViewController(state.controller),
            canOperate && state.canOperate,
            state.generation,
            state.viewportWidth && state.viewportHeight
              ? { width: state.viewportWidth, height: state.viewportHeight }
              : undefined,
          );
        }
      })
      .finally(() => {
        setControlPending(false);
      });
  }, [canOperate, environmentId, publishControl, surface, threadId]);

  const takeControl = useCallback(() => {
    if (!canOperate || !active) return;
    setControlPending(true);
    setErrorDetail(null);
    void takeCmdRef
      .current({
        environmentId,
        input: {
          threadId,
          surface,
          ...(activeTabIdRef.current !== undefined ? { tabId: activeTabIdRef.current } : {}),
        },
      })
      .then((result) => {
        if (AsyncResult.isSuccess(result)) {
          const state = result.value;
          if (state.tabId) activeTabIdRef.current = state.tabId;
          publishControl(
            mapLiveViewController(state.controller),
            canOperate && state.canOperate,
            state.generation,
            state.viewportWidth && state.viewportHeight
              ? { width: state.viewportWidth, height: state.viewportHeight }
              : undefined,
          );
        } else if (AsyncResult.isFailure(result)) {
          publishControl("unclaimed", canOperate);
          setErrorDetail(formatStreamError(result.cause));
        }
      })
      .finally(() => {
        setControlPending(false);
      });
  }, [active, canOperate, environmentId, publishControl, surface, threadId]);

  const handleBridgeInput = useCallback(
    (input: PreviewStreamInput) => {
      if (input.type === "takeControl") {
        takeControl();
        return;
      }
      if (input.type === "releaseControl") {
        releaseControl();
        return;
      }
      if (controlRef.current.controller !== "you" || !active) return;
      const event = mapPreviewInputToLiveViewEvent(input);
      if (!event) return;
      void inputCmdRef
        .current({
          environmentId,
          input: {
            threadId,
            surface,
            ...(activeTabIdRef.current !== undefined ? { tabId: activeTabIdRef.current } : {}),
            event,
          },
        })
        .then((result) => {
          if (AsyncResult.isSuccess(result)) {
            if (input.type === "probe") {
              // Echo back exact floating-point coordinates stored in `preview-stream.browser.ts`
              // so `probe.x === result.x && probe.y === result.y` matches for iOS/Android keyboard focus.
              onPacketRef.current({
                type: "probe",
                x: input.x,
                y: input.y,
                editable: result.value.editable === true,
              });
            }
          } else if (AsyncResult.isFailure(result)) {
            const msg = formatStreamError(result.cause);
            if (msg.toLowerCase().includes("take control") || msg.toLowerCase().includes("not_in_control")) {
              publishControl("unclaimed", canOperate);
            }
          }
        })
        .catch(() => undefined);
    },
    [active, canOperate, environmentId, publishControl, releaseControl, surface, takeControl, threadId],
  );

  const flushToWebView = useCallback(() => {
    onPacketRef.current({
      type: "control",
      controller: controlRef.current.controller,
      canOperate: controlRef.current.canOperate,
      generation: controlRef.current.generation,
      ...(viewportRef.current
        ? {
            viewportWidth: viewportRef.current.width,
            viewportHeight: viewportRef.current.height,
          }
        : {}),
    });
    if (lastFrameRef.current) {
      onPacketRef.current(lastFrameRef.current);
    } else if (overlay !== "streaming" && overlay !== "connecting") {
      onPacketRef.current({
        type: "wipe",
        reason:
          overlay === "private" || overlay === "paused" || overlay === "stopped" || overlay === "no_tab"
            ? overlay
            : "disconnected",
      });
    }
  }, [overlay]);

  // Subscribe to `subscribe_preview_frames` ONLY while `active === true`.
  // On deactivation (background, blur, unmount, remote re-mask): wipe canvas immediately,
  // release control if held, and tear down the stream so `unsubscribe` is sent immediately.
  useEffect(() => {
    if (!active || typeof (connectionAtomRuntime as { atom?: unknown })?.atom !== "function") {
      lastFrameRef.current = null;
      onPacketRef.current({ type: "wipe", reason: "paused" });
      if (controlRef.current.controller === "you") {
        releaseControl();
      } else {
        publishControl("unclaimed", canOperate);
      }
      setOverlay("connecting");
      return;
    }

    setOverlay("connecting");
    setErrorDetail(null);
    lastFrameRef.current = null;

    const frameAtom = connectionAtomRuntime.atom(
      Stream.unwrap(
        Effect.gen(function* () {
          const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
          return registry.runStream(
            environmentId,
            Stream.unwrap(
              Effect.gen(function* () {
                const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
                return SubscriptionRef.changes(supervisor.session).pipe(
                  Stream.switchMap((sessionOption) => {
                    if (Option.isNone(sessionOption)) {
                      return Stream.succeed<LiveStreamEvent>({ kind: "disconnected" });
                    }
                    const client = sessionOption.value.client as unknown as DynamicStreamClient;
                    const subscribe = client[GOAT2_LIVE_VIEW_METHODS.subscribePreviewFrames];
                    if (typeof subscribe !== "function") {
                      return Stream.succeed<LiveStreamEvent>({
                        kind: "error",
                        message: "Live view is not supported by this host.",
                      });
                    }
                    return subscribe({
                      threadId,
                      surface,
                      ...(tabId !== undefined ? { tabId } : {}),
                      maxWidth,
                      frameIntervalMs,
                    }).pipe(
                      Stream.map(
                        (update): LiveStreamEvent => ({
                          kind: "update",
                          update: update as Goat2PreviewFrameUpdate,
                        }),
                      ),
                      Stream.catch((cause) =>
                        Stream.succeed<LiveStreamEvent>({
                          kind: "error",
                          message: formatStreamError(cause),
                        }),
                      ),
                    );
                  }),
                );
              }),
            ),
          );
        }),
      ),
    );

    const handleFrameResult = (result: AsyncResult.AsyncResult<LiveStreamEvent, unknown>) => {
      if (!AsyncResult.isSuccess(result)) return;
      const item = result.value;
      if (item.kind === "disconnected") {
        lastFrameRef.current = null;
        publishControl("unclaimed", false);
        setOverlay("disconnected");
        onPacketRef.current({ type: "wipe", reason: "disconnected" });
        onDisconnectedRef.current?.();
        return;
      }
      if (item.kind === "error") {
        lastFrameRef.current = null;
        publishControl("unclaimed", canOperate);
        setErrorDetail(item.message);
        setOverlay("error");
        onPacketRef.current({ type: "wipe", reason: "disconnected" });
        return;
      }
      const ev = item.update.event;
      if (ev.type === "frame") {
        const packet: Extract<PreviewStreamBridgePacket, { type: "frame" }> = {
          type: "frame",
          data: ev.data,
          width: ev.width,
          height: ev.height,
          ...(ev.viewportWidth !== undefined ? { viewportWidth: ev.viewportWidth } : {}),
          ...(ev.viewportHeight !== undefined ? { viewportHeight: ev.viewportHeight } : {}),
        };
        lastFrameRef.current = packet;
        if (ev.viewportWidth && ev.viewportHeight) {
          viewportRef.current = { width: ev.viewportWidth, height: ev.viewportHeight };
        }
        setErrorDetail(null);
        setOverlay("streaming");
        onPacketRef.current(packet);
      } else if (ev.type === "unavailable") {
        lastFrameRef.current = null;
        const mapped = mapUnavailableReason(ev.reason);
        setOverlay(mapped);
        onPacketRef.current({ type: "wipe", reason: mapped });
      }
    };

    const unsubscribeFrames = appAtomRegistry.subscribe(frameAtom, handleFrameResult);
    handleFrameResult(appAtomRegistry.get(frameAtom));

    let unsubscribeControl: (() => void) | undefined;
    if (canOperate) {
      const controlAtom = connectionAtomRuntime.atom(
        Stream.unwrap(
          Effect.gen(function* () {
            const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
            return registry.runStream(
              environmentId,
              Stream.unwrap(
                Effect.gen(function* () {
                  const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
                  return SubscriptionRef.changes(supervisor.session).pipe(
                    Stream.switchMap((sessionOption) => {
                      if (Option.isNone(sessionOption)) return Stream.empty;
                      const client = sessionOption.value.client as unknown as DynamicStreamClient;
                      const subscribe = client[GOAT2_LIVE_VIEW_METHODS.subscribeControlChanged];
                      if (typeof subscribe !== "function") return Stream.empty;
                      return subscribe({ threadId, surface }).pipe(
                        Stream.map((state) => state as LiveViewControlState),
                        Stream.catch(() => Stream.empty),
                      );
                    }),
                  );
                }),
              ),
            );
          }),
        ),
      );
      unsubscribeControl = appAtomRegistry.subscribe(controlAtom, (result) => {
        if (!AsyncResult.isSuccess(result)) return;
        const state = result.value;
        publishControl(
          mapLiveViewController(state.controller),
          canOperate && state.canOperate,
          state.generation,
          state.viewportWidth && state.viewportHeight
            ? { width: state.viewportWidth, height: state.viewportHeight }
            : undefined,
        );
      });
    }

    return () => {
      unsubscribeFrames();
      unsubscribeControl?.();
      lastFrameRef.current = null;
      onPacketRef.current({ type: "wipe", reason: "paused" });
      if (controlRef.current.controller === "you") {
        void releaseCmdRef
          .current({
            environmentId,
            input: {
              threadId,
              surface,
              ...(activeTabIdRef.current !== undefined ? { tabId: activeTabIdRef.current } : {}),
            },
          })
          .catch(() => undefined);
        controlRef.current = {
          controller: "unclaimed",
          canOperate,
          generation: controlRef.current.generation,
          dialog: null,
        };
      }
    };
  }, [
    active,
    canOperate,
    environmentId,
    frameIntervalMs,
    maxWidth,
    publishControl,
    releaseControl,
    surface,
    tabId,
    threadId,
  ]);

  return {
    overlay,
    errorDetail,
    control,
    controlPending,
    handleBridgeInput,
    takeControl,
    releaseControl,
    flushToWebView,
  };
}
