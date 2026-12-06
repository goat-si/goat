import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useRef, useState } from "react";
import { Pressable, View } from "react-native";

import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { connectionAtomRuntime } from "../../connection/runtime";
import { useSafeGT } from "../../i18n/safeGT";
import {
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
  useHostComputerUseState,
} from "../../state/goat2PhoneCapabilities";
import { useAtomCommand } from "../../state/use-atom-command";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

const MOBILE_STOP_REASON = "Emergency stop requested from mobile";

export interface StopHostComputerUseInput {
  readonly reason?: string;
  readonly threadId?: string;
  readonly machine?: { readonly nodeId: string; readonly name: string };
}

/** Sends `stop_computer_use` to the host. Mobile only supports stopping; desktop resumes. */
export const stopHostComputerUseCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "stop computer use",
  execute: Effect.fn("MobileCua.stopComputerUse")(function* (
    input: StopHostComputerUseInput = {},
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Machine is not connected."));
    }
    const client = session.value.client as unknown as DynamicClient;
    const capsMethod = client["goat2.phoneCapabilities"];
    if (typeof capsMethod === "function") {
      const capabilities = yield* capsMethod(undefined).pipe(
        Effect.map((value) =>
          Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [],
        ),
        Effect.catch(() => Effect.succeed<ReadonlyArray<string>>([])),
      );
      if (!hasGoat2PhoneCapability(capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP)) {
        return yield* Effect.fail(new Error("Emergency stop is unavailable on this connection."));
      }
    }
    const stopMethod = client["goat2.stopComputerUse"];
    if (typeof stopMethod !== "function") {
      return yield* Effect.fail(new Error("Emergency stop is unavailable on this connection."));
    }
    const reason =
      typeof input.reason === "string" && input.reason.trim().length > 0
        ? input.reason.trim()
        : MOBILE_STOP_REASON;
    const payload = {
      reason,
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
      ...(input.machine !== undefined ? { machine: input.machine } : {}),
    };
    yield* stopMethod(payload).pipe(
      Effect.mapError((error) =>
        error instanceof Error ? error : new Error("Could not stop computer use."),
      ),
    );
    return { stopped: true as const };
  }),
});

export interface MobileComputerUseEmergencyStopProps {
  readonly environmentId: EnvironmentId;
  readonly threadId?: string;
  readonly machine?: { readonly nodeId: string; readonly name: string };
  readonly active: boolean;
  readonly emergencyStopped: boolean;
  /** Optional explicit host capability override; defaults to reading `phone_hello` capabilities. */
  readonly supported?: boolean;
  readonly reason?: string | null;
  readonly onStopped?: () => void;
  readonly onStop?: () => Promise<void> | void;
}

/**
 * Mobile emergency stop-only control for active desktop computer-use sessions.
 * Only renders the Stop control when the connected host advertises `computer_use_stop`.
 * Resuming is desktop-only by design.
 */
export function MobileComputerUseEmergencyStop(props: MobileComputerUseEmergencyStopProps) {
  const gt = useSafeGT();
  const stopCommand = useAtomCommand(stopHostComputerUseCommand, { reportFailure: false });
  const decodedRemote =
    props.threadId !== undefined ? decodeRemoteMachineThreadId(props.threadId) : null;
  const remoteMachine =
    props.machine ??
    (decodedRemote !== null
      ? { nodeId: decodedRemote.nodeId, name: decodedRemote.nodeId }
      : undefined);
  const isRemoteThread = remoteMachine !== undefined;
  const phoneCaps = useGoat2PhoneCapabilities(props.environmentId, props.supported === undefined);
  const supportsStop =
    props.supported ??
    hasGoat2PhoneCapability(phoneCaps.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP);
  const hostState = useHostComputerUseState(props.environmentId, supportsStop && !isRemoteThread);
  const [stopping, setStopping] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const inFlightRef = useRef(false);

  const effectiveEmergencyStopped =
    !isRemoteThread && hostState !== null ? hostState.emergencyStopped : props.emergencyStopped;
  const effectiveReason = (!isRemoteThread ? hostState?.reason : null) ?? props.reason ?? null;

  if (effectiveEmergencyStopped) {
    return (
      <View
        testID="mobile-cua-stopped-banner"
        className="gap-1 rounded-xl border border-warning-border bg-warning px-3 py-2.5"
      >
        <View className="flex-row items-center gap-2">
          <SymbolView
            name="slash.circle"
            size={14}
            tintColorClassName="accent-warning-foreground"
          />
          <Text className="font-goat-semibold text-xs text-warning-foreground">
            {gt("Computer use stopped")}
          </Text>
        </View>
        <Text className="text-xs text-foreground-muted">
          {gt("Resume computer use on your desktop to continue.")}
        </Text>
        {effectiveReason ? (
          <Text className="text-xs text-foreground-tertiary">{effectiveReason}</Text>
        ) : null}
      </View>
    );
  }

  if (!supportsStop || !props.active) {
    return null;
  }

  const handleStop = () => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    setStopping(true);
    setErrorMessage(null);
    const run = async () => {
      if (props.onStop) {
        await props.onStop();
        props.onStopped?.();
        return;
      }
      const stopInput: StopHostComputerUseInput =
        remoteMachine !== undefined
          ? {
              reason: MOBILE_STOP_REASON,
              machine: remoteMachine,
              ...(props.threadId !== undefined ? { threadId: props.threadId } : {}),
            }
          : { reason: MOBILE_STOP_REASON };
      const result = await stopCommand({
        environmentId: props.environmentId,
        input: stopInput,
      });
      if (AsyncResult.isSuccess(result)) {
        props.onStopped?.();
      } else if (AsyncResult.isFailure(result)) {
        const err = Cause.squash(result.cause);
        setErrorMessage(
          err instanceof Error && err.message.trim().length > 0
            ? err.message
            : gt("Could not stop computer use."),
        );
      }
    };
    void run()
      .catch((error: unknown) => {
        setErrorMessage(
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : gt("Could not stop computer use."),
        );
      })
      .finally(() => {
        inFlightRef.current = false;
        setStopping(false);
      });
  };

  return (
    <View
      testID="mobile-cua-stop-control"
      className="gap-2 rounded-xl border border-danger-border bg-danger px-3 py-2.5"
    >
      <View className="flex-row items-center justify-between gap-2">
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="font-goat-semibold text-xs text-danger-foreground">
            {gt("Desktop automation active")}
          </Text>
          <Text className="text-xs text-foreground-muted">
            {gt("Stop pauses desktop control immediately. Resume on desktop.")}
          </Text>
        </View>
        <Pressable
          testID="mobile-cua-stop-button"
          accessibilityRole="button"
          accessibilityLabel={gt("Stop computer use")}
          disabled={stopping}
          onPress={() => void handleStop()}
          className="min-h-[36px] flex-row items-center gap-1.5 rounded-full bg-composer-stop px-3.5 py-1.5 active:opacity-80"
        >
          {stopping ? (
            <AppActivityIndicator size="small" />
          ) : (
            <SymbolView
              name="stop.fill"
              size={12}
              tintColorClassName="accent-composer-stop-foreground"
            />
          )}
          <Text className="font-goat-semibold text-xs text-composer-stop-foreground">
            {stopping ? gt("Stopping...") : gt("Stop")}
          </Text>
        </Pressable>
      </View>
      {errorMessage ? (
        <Text className="text-xs text-danger-foreground">{errorMessage}</Text>
      ) : null}
    </View>
  );
}
