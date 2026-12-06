import {
  computerUseRun,
  hasComputerUseHistory,
} from "@goat/client-runtime/work-log/computer-use";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { useMemo, useRef, useState } from "react";
import { Pressable, View } from "react-native";

import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import type { ThreadFeedEntry } from "../../lib/threadActivity";
import {
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
  useHostComputerUseState,
} from "../../state/goat2PhoneCapabilities";
import { useAtomCommand } from "../../state/use-atom-command";
import { stopHostComputerUseCommand } from "./MobileComputerUseEmergencyStop";

export interface RemoteMachineTarget {
  readonly nodeId: string;
  readonly name: string;
}

export interface ActiveThreadAutomation {
  readonly active: boolean;
  readonly target: string | null;
  readonly threadId: string | null;
}

/**
 * Inspects a thread's feed for an active (running) computer-use or automation call.
 * Runs outside collapsed work-log cards so the persistent top strip stays reachable.
 */
export function findActiveThreadAutomation(
  feed: ReadonlyArray<ThreadFeedEntry>,
): ActiveThreadAutomation {
  for (let i = feed.length - 1; i >= 0; i -= 1) {
    const entry = feed[i];
    if (!entry || !("activities" in entry) || !Array.isArray(entry.activities)) continue;
    for (let j = entry.activities.length - 1; j >= 0; j -= 1) {
      const activity = entry.activities[j];
      const item = activity?.projectedItem?.item;
      if (!item) continue;
      const run = computerUseRun(item);
      if (!run && !hasComputerUseHistory(item)) continue;
      if (item.status === "running" || item.status === "waiting") {
        const candidateThreadId =
          typeof activity?.projectedItem?.sourceThreadId === "string"
            ? activity.projectedItem.sourceThreadId
            : typeof item.threadId === "string"
              ? item.threadId
              : null;
        return { active: true, target: run?.target ?? null, threadId: candidateThreadId };
      }
    }
  }
  return { active: false, target: null, threadId: null };
}

export interface MobileAutomationStripProps {
  readonly environmentId: EnvironmentId;
  readonly threadId?: ThreadId;
  readonly machine?: RemoteMachineTarget;
  readonly feed: ReadonlyArray<ThreadFeedEntry>;
  readonly topInset?: number;
  /** Optional explicit host capability override (mainly for tests). */
  readonly supported?: boolean;
  /** Optional override for emergency stop handler (mainly for tests). */
  readonly onStop?: () => Promise<void> | void;
}

/**
 * Persistent top automation strip pinned above the thread feed whenever computer use
 * is active (or emergency-stopped), giving 1-tap Emergency Stop without expanding
 * collapsed work-log cards. Quiet monochrome chrome, zero accent bars, zero pill soup.
 */
function formatStopFailureMessage(value: unknown, fallback: string): string {
  if (value instanceof Error) {
    const trimmed = value.message.trim();
    if (trimmed.length > 0) {
      return trimmed;
    }
  }
  return fallback;
}

export function MobileAutomationStrip(props: MobileAutomationStripProps) {
  const gt = useSafeGT();
  const stopCommand = useAtomCommand(stopHostComputerUseCommand, { reportFailure: false });
  const activeAutomation = useMemo(() => findActiveThreadAutomation(props.feed), [props.feed]);
  const effectiveThreadId = props.threadId ?? activeAutomation.threadId ?? undefined;
  const decodedRemote =
    effectiveThreadId !== undefined ? decodeRemoteMachineThreadId(effectiveThreadId) : null;
  const remoteMachine: RemoteMachineTarget | undefined =
    props.machine ??
    (decodedRemote !== null
      ? { nodeId: decodedRemote.nodeId, name: decodedRemote.nodeId }
      : undefined);
  const isRemoteThread = remoteMachine !== undefined;
  const phoneCaps = useGoat2PhoneCapabilities(
    props.environmentId,
    props.supported === undefined,
  );
  const supportsStop =
    props.supported ??
    hasGoat2PhoneCapability(phoneCaps.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP);
  const hostState = useHostComputerUseState(props.environmentId, supportsStop && !isRemoteThread);
  const scopeKey = `${props.environmentId}:${effectiveThreadId ?? ""}:${remoteMachine?.nodeId ?? ""}`;
  const [stoppedScopeKey, setStoppedScopeKey] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const [errorState, setErrorState] = useState<{
    readonly scopeKey: string;
    readonly message: string;
  } | null>(null);
  const inFlightRef = useRef(false);

  const stoppedLocally = stoppedScopeKey === scopeKey;
  const errorMessage = errorState?.scopeKey === scopeKey ? errorState.message : null;
  const effectiveStopped =
    !isRemoteThread && hostState !== null ? hostState.emergencyStopped : stoppedLocally;

  if (!effectiveStopped && (!activeAutomation.active || !supportsStop)) {
    return null;
  }

  const handleStop = async () => {
    if (inFlightRef.current || stopping) return;
    const targetScopeKey = scopeKey;
    inFlightRef.current = true;
    setStopping(true);
    setErrorState(null);
    const fallbackMessage = gt("Could not stop computer use.");
    const stopInput =
      remoteMachine !== undefined
        ? {
            machine: remoteMachine,
            ...(effectiveThreadId !== undefined ? { threadId: effectiveThreadId } : {}),
          }
        : {};
    try {
      if (props.onStop) {
        await props.onStop();
        setStoppedScopeKey(targetScopeKey);
      } else {
        const result = await stopCommand({
          environmentId: props.environmentId,
          input: stopInput,
        });
        if (AsyncResult.isFailure(result)) {
          setErrorState({
            scopeKey: targetScopeKey,
            message: formatStopFailureMessage(Cause.squash(result.cause), fallbackMessage),
          });
        } else {
          setStoppedScopeKey(targetScopeKey);
        }
      }
    } catch (error) {
      setErrorState({
        scopeKey: targetScopeKey,
        message: formatStopFailureMessage(error, fallbackMessage),
      });
    }
    inFlightRef.current = false;
    setStopping(false);
  };

  if (effectiveStopped) {
    return (
      <View
        testID="mobile-automation-strip-stopped"
        style={props.topInset ? { paddingTop: props.topInset } : undefined}
        className="border-b border-border bg-card px-4 py-2.5"
      >
        <View className="flex-row items-center justify-between gap-3">
          <View className="min-w-0 flex-1 flex-row items-center gap-2">
            <SymbolView
              name="slash.circle"
              size={14}
              tintColorClassName="accent-foreground-muted"
            />
            <Text numberOfLines={1} className="font-goat-semibold text-xs text-foreground">
              {gt("Computer use stopped")}
            </Text>
          </View>
          <Text numberOfLines={1} className="text-xs text-foreground-muted">
            {gt("Resume on desktop")}
          </Text>
        </View>
      </View>
    );
  }

  return (
    <View
      testID="mobile-automation-strip"
      style={props.topInset ? { paddingTop: props.topInset } : undefined}
      className="gap-1 border-b border-border bg-card px-4 py-2"
    >
      <View className="flex-row items-center justify-between gap-3">
        <View className="min-w-0 flex-1 flex-row items-center gap-2">
          <SymbolView
            name="desktopcomputer"
            size={14}
            tintColorClassName="accent-foreground"
          />
          <Text numberOfLines={1} className="min-w-0 flex-1 font-goat-medium text-xs text-foreground">
            {activeAutomation.target
              ? gt("Controlling {target}", { target: activeAutomation.target })
              : gt("Computer use active")}
          </Text>
        </View>
        <Pressable
          testID="mobile-automation-strip-stop"
          accessibilityRole="button"
          accessibilityLabel={gt("Emergency stop")}
          accessibilityState={{ disabled: stopping }}
          disabled={stopping}
          onPress={() => void handleStop()}
          className="min-h-[36px] flex-row items-center justify-center gap-1.5 rounded-xl bg-danger px-3 py-1.5 active:opacity-80"
        >
          {stopping ? (
            <AppActivityIndicator size="small" />
          ) : (
            <SymbolView
              name="stop.fill"
              size={11}
              tintColorClassName="accent-danger-foreground"
            />
          )}
          <Text className="font-goat-semibold text-xs text-danger-foreground">
            {stopping ? gt("Stopping…") : gt("Emergency stop")}
          </Text>
        </Pressable>
      </View>
      {errorMessage ? (
        <Text
          testID="mobile-automation-strip-error"
          accessibilityRole="alert"
          className="text-xs text-danger-foreground"
        >
          {errorMessage}
        </Text>
      ) : null}
    </View>
  );
}
