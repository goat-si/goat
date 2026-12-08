import { StackActions, useNavigation } from "@react-navigation/native";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  subscribeMobileFleetSnapshots,
} from "@goat/client-runtime/goat2/fleet-interest";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import type { EnvironmentId, RunId, ThreadId } from "@goat/contracts";
import { backgroundWorkHoldsCompletion } from "@goat/shared/orchestrationV2PendingBackgroundWork";
import { keptResultPlace } from "@goat/shared/turnThreadTargets";
import { use, useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";

import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { cn } from "../../lib/cn";
import { useQuietThreadShell } from "../../state/entities";
import { useTurnItemDetail } from "../../state/queries";
import {
  createKnownMachinesSelector,
  type KnownMachines,
  lookupMobileTurnThread,
  type MobileTurnThreadTarget,
  TurnThreadTargetsContext,
} from "./turnThreadCards.logic";

// The threads a turn started (thread.launch, task.create, thread_created) or messaged, as live cards after its answer,
// as on the web (apps/web/src/v1/components/chat/TurnThreadCards.tsx). A thread on another machine shows the card the
// environment relays for it and opens like any relayed thread.

const VISIBLE_CARDS = 3;

type CardStatus = "working" | "waiting" | "done" | "failed" | "idle";

const STATUS: Record<CardStatus, { readonly label: string; readonly dot: string }> = {
  working: { label: "Working", dot: "bg-adaptive-sky-600-400" },
  waiting: { label: "Waiting", dot: "bg-adaptive-amber-600-400" },
  done: { label: "Done", dot: "bg-adaptive-emerald-600-400" },
  failed: { label: "Failed", dot: "bg-adaptive-rose-600-400" },
  idle: { label: "Not started", dot: "bg-foreground-muted" },
};

function cardStatus(shell: EnvironmentThreadShell): CardStatus {
  if (shell.hasPendingApprovals || shell.hasPendingUserInput || shell.pendingSubagentRequest != null)
    return "waiting";
  const runtime = shell.runtime?.status;
  if (
    runtime === "preparing" ||
    runtime === "starting" ||
    runtime === "running" ||
    runtime === "waiting" ||
    runtime === "queued"
  )
    return "working";
  const run = shell.latestRun?.status;
  if (run === "failed" || run === "interrupted" || run === "cancelled") return "failed";
  // An idle thread still waiting on its background work or children has not finished.
  if (backgroundWorkHoldsCompletion(shell.pendingBackgroundTasks)) return "working";
  return run === undefined ? "idle" : "done";
}

/** The machines this phone knows through an environment (its fleet). */
function useKnownMachines(environmentId: EnvironmentId): KnownMachines {
  const [select] = useState(createKnownMachinesSelector);
  const read = useCallback(() => select(getMobileFleetSnapshots(), String(environmentId)), [select, environmentId]);
  return useSyncExternalStore(subscribeMobileFleetSnapshots, read, read);
}

/** The cards for the threads run `runId` started or messaged; nothing when it reached none. */
export function TurnThreadCards(props: {
  readonly runId: RunId | null;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}) {
  const byRun = use(TurnThreadTargetsContext);
  const targets = props.runId === null ? undefined : byRun.get(props.runId);
  if (targets === undefined || targets.length === 0) return null;
  return (
    <TurnThreadCardsList
      targets={targets}
      environmentId={props.environmentId}
      threadId={props.threadId}
    />
  );
}

function TurnThreadCardsList(props: {
  readonly targets: ReadonlyArray<MobileTurnThreadTarget>;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}) {
  const [showAll, setShowAll] = useState(false);
  const known = useKnownMachines(props.environmentId);
  const { targets } = props;
  const shown = showAll ? targets : targets.slice(0, VISIBLE_CARDS);
  const hidden = targets.length - shown.length;
  // A thread relayed from another machine starts its children there: a card without a host is on that machine.
  const contextNodeId = decodeRemoteMachineThreadId(props.threadId)?.nodeId ?? null;
  return (
    <View className="mt-2 gap-1.5" testID="turn-thread-cards">
      {shown.map((target) => (
        <TurnThreadCard
          key={`${target.nodeId ?? target.host ?? ""}:${target.threadId}`}
          target={target}
          environmentId={props.environmentId}
          contextNodeId={contextNodeId}
          known={known}
        />
      ))}
      {hidden > 0 ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => setShowAll(true)}
          className="self-start rounded-md px-2 py-1 active:opacity-70"
        >
          <Text className="text-xs text-foreground-secondary">+{hidden} more</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

function TurnThreadCard(props: {
  readonly target: MobileTurnThreadTarget;
  readonly environmentId: EnvironmentId;
  readonly contextNodeId: string | null;
  readonly known: KnownMachines;
}) {
  const { target, environmentId } = props;
  const navigation = useNavigation();
  const named = lookupMobileTurnThread(target, props.known, props.contextNodeId);
  const resolvable = !named.ambiguous && named.unknownHost === null;
  const namedShell = useQuietThreadShell(resolvable ? scopeThreadRef(environmentId, named.threadId as ThreadId) : null);
  // A turn read from the log names no machine for its threads (the log keeps no tool output): when the thread is not
  // here, the call's kept output says which machine it runs on (get_turn_item), and that machine is then linked.
  const result = target.result !== undefined && namedShell === null && !named.ambiguous ? target.result : null;
  const kept = useTurnItemDetail(result === null ? null : { environmentId, row: result });
  const keptPlace = result === null ? null : keptResultPlace(target.threadId, kept.data?.item);
  const place = keptPlace === null ? named : lookupMobileTurnThread(keptPlace, props.known, props.contextNodeId);
  const placedShell = useQuietThreadShell(
    keptPlace === null ? null : scopeThreadRef(environmentId, place.threadId as ThreadId),
  );
  const shell = keptPlace === null ? namedShell : placedShell;
  const machineNodeId = place.machine?.nodeId ?? null;
  const machineName = place.machine === null ? null : place.machine.name.trim() || place.machine.nodeId;
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the relaying host's link to the card's machine while the card is shown, so its card arrives and stays live.
  useEffect(() => {
    if (machineNodeId === null || machineName === null) return;
    return holdMobileMachineInterest(
      String(environmentId),
      { nodeId: machineNodeId, name: machineName },
      "visible",
      { open: true },
    );
  }, [environmentId, machineNodeId, machineName]);

  const title = shell?.title.trim() || target.title || "Another thread";
  const openable = shell !== null && shell.deletedAt === null;
  const status = shell === null ? null : cardStatus(shell);
  const started = target.via === "launch" ? "Started in this turn" : "Messaged in this turn";
  const excerpt = shell?.source.latestAnswerExcerpt?.trim();
  const detail =
    shell === null
      ? place.ambiguous
        ? `On ${target.host ?? ""} · more than one machine has that name`
        : machineName !== null
          ? `On ${machineName} · can't reach it from here right now`
          : place.unknownHost !== null
            ? `On ${place.unknownHost} · that machine isn't connected to this app`
            : result !== null && kept.isPending
              ? "Finding where it runs…"
              : "Not available in this app"
      : shell.deletedAt !== null
        ? "Deleted"
        : excerpt
          ? excerpt
          : machineName !== null
            ? `${machineName} · ${started}`
            : started;
  const content = (
    <View className="flex-row items-center gap-3 rounded-lg border border-border px-3 py-2">
      <View className="size-8 items-center justify-center rounded-lg bg-subtle">
        <SymbolView
          name={target.via === "launch" ? "arrow.up.right.circle" : "bubble.left"}
          size={15}
          tintColorClassName="accent-foreground-muted"
          type="monochrome"
        />
      </View>
      <View className="min-w-0 flex-1">
        <Text numberOfLines={1} className="font-goat-medium text-sm text-foreground">
          {title}
        </Text>
        <Text numberOfLines={1} className="text-xs text-foreground-muted">
          {detail}
        </Text>
      </View>
      {status !== null ? (
        <View className="flex-row items-center gap-1.5">
          <View className={cn("size-1.5 rounded-full", STATUS[status].dot)} />
          <Text className="text-xs text-foreground-muted">{STATUS[status].label}</Text>
        </View>
      ) : null}
    </View>
  );
  return openable ? (
    <Pressable
      accessibilityRole="link"
      accessibilityLabel={`Open ${title}${status === null ? "" : `, ${STATUS[status].label}`}`}
      accessibilityHint={detail}
      onPress={() =>
        navigation.dispatch(
          StackActions.push("Thread", { environmentId: String(environmentId), threadId: place.threadId }),
        )
      }
      className="active:opacity-70"
    >
      {content}
    </Pressable>
  ) : (
    <View accessible accessibilityLabel={`${title}. ${detail}`}>
      {content}
    </View>
  );
}
