import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";
import {
  classifyLiveViewError,
  requiredLiveControlCapability,
  requiredPreviewFrameCapability,
  type Goat2LiveViewSurface,
} from "./liveViewStatus";

// The live view's wire types, capability preflight, host commands and stream atoms. The hook that
// serializes control over them is useGoat2LiveView.ts.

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
  readonly capturedAt?: number;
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

export interface Goat2LiveViewActionResult {
  readonly ok: boolean;
  readonly errorMessage?: string;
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

interface LiveViewNavigateRequest {
  readonly threadId: string;
  readonly tabId?: string;
  readonly url: string;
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

function readClientCapabilities(
  client: DynamicClient,
): Effect.Effect<ReadonlyArray<string> | null> {
  const capsMethod = client["goat2.phoneCapabilities"];
  if (typeof capsMethod !== "function") {
    return Effect.succeed(null);
  }
  return capsMethod(undefined).pipe(
    Effect.map((value) =>
      Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [],
    ),
    Effect.catch(() => Effect.succeed<ReadonlyArray<string>>([])),
  );
}

export function executeGoat2LiveViewTakeControl(
  client: DynamicClient,
  input: LiveViewControlRequest,
): Effect.Effect<Goat2LiveViewControlState | null, unknown> {
  return Effect.gen(function* () {
    const capabilities = yield* readClientCapabilities(client);
    if (
      capabilities !== null &&
      !capabilities.includes(requiredLiveControlCapability(input.surface))
    ) {
      return yield* Effect.fail(new Error("Live control is not enabled on this host."));
    }
    const method = client["goat2.liveViewTakeControl"];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Live view control is unavailable on this host."));
    }
    const value = yield* method(input);
    return asControlState(value);
  });
}

export function executeGoat2LiveViewInput(
  client: DynamicClient,
  input: LiveViewInputRequest,
): Effect.Effect<unknown, unknown> {
  return Effect.gen(function* () {
    const capabilities = yield* readClientCapabilities(client);
    if (
      capabilities !== null &&
      !capabilities.includes(requiredLiveControlCapability(input.surface))
    ) {
      return yield* Effect.fail(new Error("Live control is not enabled on this host."));
    }
    const method = client["goat2.liveViewInput"];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Live view input is unavailable on this host."));
    }
    return yield* method(input);
  });
}

/** Opens `url` in the live browser tab; the host takes the tab's lease for this phone. */
export function executeGoat2LiveViewNavigate(
  client: DynamicClient,
  input: LiveViewNavigateRequest,
): Effect.Effect<Goat2LiveViewControlState | null, unknown> {
  return Effect.gen(function* () {
    const capabilities = yield* readClientCapabilities(client);
    if (capabilities !== null && !capabilities.includes(requiredLiveControlCapability("browser"))) {
      return yield* Effect.fail(new Error("Live control is not enabled on this host."));
    }
    const method = client["goat2.liveViewNavigate"];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("Opening an address is unavailable on this host."));
    }
    const value = yield* method(input);
    return asControlState(value);
  });
}

export function createGoat2PreviewFramesStream(
  client: unknown,
  input: {
    readonly threadId: string;
    readonly surface: Goat2LiveViewSurface;
    readonly tabId: string | null;
  },
): Stream.Stream<Goat2PreviewFrameEvent | null, never> {
  const dynamicClient = client as DynamicClient;
  const streamClient = client as DynamicStreamClient;
  return Stream.unwrap(
    Effect.gen(function* () {
      const capabilities = yield* readClientCapabilities(dynamicClient);
      if (
        capabilities !== null &&
        !capabilities.includes(requiredPreviewFrameCapability(input.surface))
      ) {
        return Stream.succeed<Goat2PreviewFrameEvent | null>({
          type: "unavailable",
          reason: "host_unsupported",
        });
      }
      const subscribe = streamClient["goat2.subscribePreviewFrames"];
      if (typeof subscribe !== "function") {
        return Stream.succeed<Goat2PreviewFrameEvent | null>({
          type: "unavailable",
          reason: "host_unsupported",
        });
      }
      return subscribe({
        threadId: input.threadId,
        surface: input.surface,
        ...(input.tabId !== null ? { tabId: input.tabId } : {}),
        maxWidth: 960,
        frameIntervalMs: input.surface === "browser" ? 200 : 500,
      }).pipe(
        Stream.map(asPreviewFrameEvent),
        Stream.filter((ev): ev is Goat2PreviewFrameEvent => ev !== null),
        Stream.catch((error) =>
          Stream.succeed<Goat2PreviewFrameEvent | null>({
            type: "unavailable",
            reason: classifyLiveViewError(error),
          }),
        ),
      );
    }),
  );
}

export const goat2LiveViewTakeControlCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "take live view control",
  execute: Effect.fn("MobileLiveView.takeControl")(function* (input: LiveViewControlRequest) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    return yield* executeGoat2LiveViewTakeControl(
      session.value.client as unknown as DynamicClient,
      input,
    );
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
    return yield* executeGoat2LiveViewInput(
      session.value.client as unknown as DynamicClient,
      input,
    );
  }),
});

export const goat2LiveViewNavigateCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "open address in live view",
  execute: Effect.fn("MobileLiveView.navigate")(function* (input: LiveViewNavigateRequest) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    return yield* executeGoat2LiveViewNavigate(
      session.value.client as unknown as DynamicClient,
      input,
    );
  }),
});

export function makePreviewFramesAtom(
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
                  return createGoat2PreviewFramesStream(sessionOption.value.client, {
                    threadId,
                    surface,
                    tabId,
                  });
                }),
              );
            }),
          ),
        );
      }),
    ),
  );
}

export function makeLiveViewControlAtom(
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
