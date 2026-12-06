import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useMemo, useRef, useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { appAtomRegistry } from "../../state/atom-registry";
import { useAtomCommand } from "../../state/use-atom-command";
export { mapLiveViewTouchToPoint } from "./liveViewCoords";

export type Goat2LiveViewSurface = "browser" | "desktop";

export interface Goat2LiveViewCursorPoint {
  readonly fx: number;
  readonly fy: number;
}

export interface Goat2PreviewFrame {
  readonly type: "frame";
  readonly seq: number;
  readonly width: number;
  readonly height: number;
  readonly viewportWidth?: number;
  readonly viewportHeight?: number;
  readonly mime: string;
  readonly data: string;
  readonly cursor?: { readonly x: number; readonly y: number; readonly visible?: boolean };
  readonly cursorState?: {
    readonly phase?: string;
    readonly point?: Goat2LiveViewCursorPoint;
  };
}

export type Goat2PreviewFrameEvent =
  | Goat2PreviewFrame
  | { readonly type: "unavailable"; readonly reason: string };

export interface Goat2LiveViewControlState {
  readonly threadId: string;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId?: string;
  readonly controller: string;
  readonly canOperate: boolean;
  readonly generation: number;
  readonly viewportWidth?: number;
  readonly viewportHeight?: number;
}

export type Goat2LiveViewInputEvent =
  | {
      readonly type: "mouse";
      readonly action: "move" | "down" | "up";
      readonly x: number;
      readonly y: number;
      readonly button: "none" | "left" | "middle" | "right";
      readonly buttons: number;
      readonly clickCount: number;
      readonly modifiers: number;
    }
  | {
      readonly type: "wheel";
      readonly x: number;
      readonly y: number;
      readonly deltaX: number;
      readonly deltaY: number;
      readonly modifiers: number;
    }
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "probe"; readonly x: number; readonly y: number }
  | { readonly type: "history"; readonly direction: "back" | "forward" }
  | { readonly type: "reload"; readonly ignoreCache?: boolean };

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

type DynamicStreamClient = Record<
  string,
  ((payload?: unknown) => Stream.Stream<unknown, unknown>) | undefined
>;

interface LiveViewControlRequest {
  readonly threadId: string;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId?: string;
}

interface LiveViewInputRequest extends LiveViewControlRequest {
  readonly event: Goat2LiveViewInputEvent;
}

function asControlState(value: unknown): Goat2LiveViewControlState | null {
  if (typeof value !== "object" || value === null) return null;
  const rec = value as Record<string, unknown>;
  if (
    typeof rec.threadId !== "string" ||
    (rec.surface !== "browser" && rec.surface !== "desktop") ||
    typeof rec.controller !== "string" ||
    typeof rec.canOperate !== "boolean"
  ) {
    return null;
  }
  return value as Goat2LiveViewControlState;
}

function asPreviewFrameEvent(value: unknown): Goat2PreviewFrameEvent | null {
  if (typeof value !== "object" || value === null) return null;
  const rec = value as Record<string, unknown>;
  if (
    rec.type === "frame" &&
    typeof rec.data === "string" &&
    typeof rec.mime === "string" &&
    typeof rec.width === "number" &&
    typeof rec.height === "number"
  ) {
    return value as Goat2PreviewFrame;
  }
  if (rec.type === "unavailable" && typeof rec.reason === "string") {
    return { type: "unavailable", reason: rec.reason };
  }
  return null;
}

export const goat2LiveViewTakeControlCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "take live view control",
  execute: Effect.fn("MobileLiveView.takeControl")(function* (input: LiveViewControlRequest) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    const client = session.value.client as unknown as DynamicClient;
    const method = client["goat2.liveViewTakeControl"];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Live view control is unavailable on this host."));
    }
    const value = yield* method(input);
    return asControlState(value);
  }),
});

export const goat2LiveViewReleaseControlCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "release live view control",
  execute: Effect.fn("MobileLiveView.releaseControl")(function* (input: LiveViewControlRequest) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return null;
    }
    const client = session.value.client as unknown as DynamicClient;
    const method = client["goat2.liveViewReleaseControl"];
    if (typeof method !== "function") {
      return null;
    }
    const value = yield* method(input);
    return asControlState(value);
  }),
});

export const goat2LiveViewInputCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "send live view input",
  execute: Effect.fn("MobileLiveView.sendInput")(function* (input: LiveViewInputRequest) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    const client = session.value.client as unknown as DynamicClient;
    const method = client["goat2.liveViewInput"];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Live view input is unavailable on this host."));
    }
    return yield* method(input);
  }),
});

function makePreviewFramesAtom(
  environmentId: EnvironmentId,
  threadId: string,
  surface: Goat2LiveViewSurface,
  tabId: string | null,
) {
  return connectionAtomRuntime.atom(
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
                    return Stream.succeed<Goat2PreviewFrameEvent | null>({
                      type: "unavailable",
                      reason: "disconnected",
                    });
                  }
                  const client = sessionOption.value.client as unknown as DynamicStreamClient;
                  const subscribe = client["goat2.subscribePreviewFrames"];
                  if (typeof subscribe !== "function") {
                    return Stream.succeed<Goat2PreviewFrameEvent | null>({
                      type: "unavailable",
                      reason: "unsupported",
                    });
                  }
                  return subscribe({
                    threadId,
                    surface,
                    ...(tabId !== null ? { tabId } : {}),
                    maxWidth: 960,
                    frameIntervalMs: surface === "browser" ? 200 : 500,
                  }).pipe(
                    Stream.map(asPreviewFrameEvent),
                    Stream.filter((ev): ev is Goat2PreviewFrameEvent => ev !== null),
                    Stream.catch(() =>
                      Stream.succeed<Goat2PreviewFrameEvent | null>({
                        type: "unavailable",
                        reason: "unavailable",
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
}

function makeLiveViewControlAtom(
  environmentId: EnvironmentId,
  threadId: string,
  surface: Goat2LiveViewSurface,
  tabId: string | null,
) {
  return connectionAtomRuntime.atom(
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
                    return Stream.succeed<Goat2LiveViewControlState | null>(null);
                  }
                  const client = sessionOption.value.client as unknown as DynamicStreamClient;
                  const subscribe = client["goat2.subscribeLiveViewControl"];
                  if (typeof subscribe !== "function") {
                    return Stream.succeed<Goat2LiveViewControlState | null>(null);
                  }
                  return subscribe({
                    threadId,
                    surface,
                    ...(tabId !== null ? { tabId } : {}),
                  }).pipe(
                    Stream.map(asControlState),
                    Stream.filter((state): state is Goat2LiveViewControlState => state !== null),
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
}

export interface UseGoat2LiveViewResult {
  readonly frame: Goat2PreviewFrame | null;
  readonly unavailableReason: string | null;
  readonly control: Goat2LiveViewControlState | null;
  readonly busy: boolean;
  readonly errorMessage: string | null;
  readonly takeControl: () => Promise<void>;
  readonly releaseControl: () => Promise<void>;
  readonly sendInput: (event: Goat2LiveViewInputEvent) => Promise<void>;
}

export function useGoat2LiveView(params: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId: string | null;
  readonly enabled: boolean;
}): UseGoat2LiveViewResult {
  const { environmentId, threadId, surface, tabId, enabled } = params;
  const takeCmd = useAtomCommand(goat2LiveViewTakeControlCommand, { reportFailure: false });
  const releaseCmd = useAtomCommand(goat2LiveViewReleaseControlCommand, { reportFailure: false });
  const inputCmd = useAtomCommand(goat2LiveViewInputCommand, { reportFailure: false });

  const framesAtom = useMemo(
    () =>
      enabled && typeof (connectionAtomRuntime as { atom?: unknown })?.atom === "function"
        ? makePreviewFramesAtom(environmentId, threadId, surface, tabId)
        : null,
    [environmentId, threadId, surface, tabId, enabled],
  );
  const controlAtom = useMemo(
    () =>
      enabled && typeof (connectionAtomRuntime as { atom?: unknown })?.atom === "function"
        ? makeLiveViewControlAtom(environmentId, threadId, surface, tabId)
        : null,
    [environmentId, threadId, surface, tabId, enabled],
  );

  const [frameState, setFrameState] = useState<{
    readonly frame: Goat2PreviewFrame | null;
    readonly unavailableReason: string | null;
  }>({ frame: null, unavailableReason: null });
  const [control, setControl] = useState<Goat2LiveViewControlState | null>(null);
  const [busy, setBusy] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const inControlRef = useRef(false);
  const releaseCmdRef = useRef(releaseCmd);

  useEffect(() => {
    releaseCmdRef.current = releaseCmd;
  });

  useEffect(() => {
    inControlRef.current = control?.controller === "you";
  }, [control]);

  useEffect(() => {
    setFrameState({ frame: null, unavailableReason: null });
    if (!framesAtom) {
      return;
    }
    let active = true;
    const apply = (result: AsyncResult.AsyncResult<Goat2PreviewFrameEvent | null, unknown>) => {
      if (!active || !AsyncResult.isSuccess(result) || result.value === null) return;
      if (result.value.type === "frame") {
        setFrameState({ frame: result.value, unavailableReason: null });
      } else {
        setFrameState({ frame: null, unavailableReason: result.value.reason });
      }
    };
    apply(appAtomRegistry.get(framesAtom));
    const unsubscribe = appAtomRegistry.subscribe(framesAtom, apply);
    return () => {
      active = false;
      unsubscribe();
    };
  }, [framesAtom]);

  useEffect(() => {
    setControl(null);
    setErrorMessage(null);
    if (!controlAtom) {
      return;
    }
    let active = true;
    const apply = (result: AsyncResult.AsyncResult<Goat2LiveViewControlState | null, unknown>) => {
      if (!active || !AsyncResult.isSuccess(result)) return;
      setControl(result.value);
    };
    apply(appAtomRegistry.get(controlAtom));
    const unsubscribe = appAtomRegistry.subscribe(controlAtom, apply);
    return () => {
      active = false;
      unsubscribe();
      if (inControlRef.current) {
        inControlRef.current = false;
        void releaseCmdRef.current({
          environmentId,
          input: { threadId, surface, ...(tabId !== null ? { tabId } : {}) },
        });
      }
    };
  }, [controlAtom, environmentId, threadId, surface, tabId]);

  const takeControl = async () => {
    setBusy(true);
    setErrorMessage(null);
    const result = await takeCmd({
      environmentId,
      input: { threadId, surface, ...(tabId !== null ? { tabId } : {}) },
    });
    if (AsyncResult.isSuccess(result)) {
      if (result.value !== null) setControl(result.value);
    } else if (AsyncResult.isFailure(result)) {
      const err = Cause.squash(result.cause);
      setErrorMessage(err instanceof Error && err.message.trim() ? err.message : "Could not take control.");
    }
    setBusy(false);
  };

  const releaseControl = async () => {
    setBusy(true);
    setErrorMessage(null);
    const result = await releaseCmd({
      environmentId,
      input: { threadId, surface, ...(tabId !== null ? { tabId } : {}) },
    });
    if (AsyncResult.isSuccess(result)) {
      setControl(result.value);
    } else if (AsyncResult.isFailure(result)) {
      const err = Cause.squash(result.cause);
      setErrorMessage(
        err instanceof Error && err.message.trim() ? err.message : "Could not release control.",
      );
    }
    setBusy(false);
  };

  const sendInput = async (event: Goat2LiveViewInputEvent) => {
    const result = await inputCmd({
      environmentId,
      input: { threadId, surface, ...(tabId !== null ? { tabId } : {}), event },
    });
    if (AsyncResult.isFailure(result)) {
      const err = Cause.squash(result.cause);
      if (err instanceof Error && err.message.trim()) {
        setErrorMessage(err.message);
      }
    }
  };

  return {
    frame: frameState.frame,
    unavailableReason: frameState.unavailableReason,
    control,
    busy,
    errorMessage,
    takeControl,
    releaseControl,
    sendInput,
  };
}

// Keep unused Atom import referenced only if needed by type helpers; remove if unused.
void Atom;
