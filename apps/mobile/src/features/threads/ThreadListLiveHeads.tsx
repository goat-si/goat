// FLEET-WIRE-3 (#4502): Home's rows for other machines' running and needs-you threads whose shell is not loaded here,
// from the fleet feed's live heads, so an unlinked busy machine's work shows without opening its link. A tap opens the
// remote thread as its loaded shell's row would; once that shell loads, the thread is listed by its own row only.
import { fleetLiveHeadsOf, fleetMachineOnline } from "@goat2/client";
import { getMobileFleetSnapshots, subscribeMobileFleetSnapshots, type MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";
import { memo, useMemo, useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { mobileLiveHeadRows, type ListedThread } from "../fleet/fleetLiveHeads";

type ThreadRef = Pick<EnvironmentThreadShell, "environmentId" | "id">;

const NO_SUBSCRIBE = () => () => {};

function liveHeadsSignature(snapshots: ReadonlyArray<MobileFleetSnapshot>): string {
  if (snapshots.length === 0) return "";
  const parts: string[] = [];
  for (const snap of snapshots) {
    parts.push(`${snap.environmentId}\0${snap.localNodeId}`);
    for (const machine of snap.machines) {
      const online = fleetMachineOnline(machine.status);
      const liveHeads = online && machine.cached !== true ? fleetLiveHeadsOf(machine) : undefined;
      if (liveHeads === undefined) continue;
      parts.push(
        `${machine.status.machine.nodeId}:${machine.status.machine.name}:${
          liveHeads.heads.length === 0 ? "0" : JSON.stringify(liveHeads.heads)
        }`,
      );
    }
  }
  return parts.join("\0");
}

let cachedLiveHeadSnapshots: ReadonlyArray<MobileFleetSnapshot> = [];
let cachedLiveHeadSignature = "";

/**
 * Projects fleet snapshots to ignore telemetry-only churn (`sample`, `lastSeenAt`) so
 * `ThreadListLiveHeads` does not re-scan all threads on every host heartbeat.
 */
function getLiveHeadsRelevantSnapshots(): ReadonlyArray<MobileFleetSnapshot> {
  const current = getMobileFleetSnapshots();
  const nextSignature = liveHeadsSignature(current);
  if (nextSignature === cachedLiveHeadSignature) return cachedLiveHeadSnapshots;
  cachedLiveHeadSignature = nextSignature;
  cachedLiveHeadSnapshots = current;
  return current;
}

export const ThreadListLiveHeads = memo(function ThreadListLiveHeads(props: {
  readonly visible: boolean;
  readonly pane?: "screen" | "sidebar";
  /** Every thread shell the list holds: a thread the list shows is listed by its own row, never here. */
  readonly threads: ReadonlyArray<ListedThread>;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly onSelectThread: (thread: ThreadRef) => void;
}) {
  const gt = useSafeGT();
  // A hidden pane takes no fleet updates; it reads the latest snapshots when it shows again.
  const snapshots = useSyncExternalStore(
    props.visible ? subscribeMobileFleetSnapshots : NO_SUBSCRIBE,
    getLiveHeadsRelevantSnapshots,
    getLiveHeadsRelevantSnapshots,
  );
  const rows = useMemo(
    () => mobileLiveHeadRows(snapshots, props.threads, props.selectedEnvironmentId),
    [snapshots, props.threads, props.selectedEnvironmentId],
  );
  if (rows.length === 0) return null;
  const sidebar = props.pane === "sidebar";
  const muted = sidebar ? "text-drawer-foreground-muted" : "text-foreground-tertiary";
  return (
    <View testID="home-live-heads">
      <View className={cn("mb-1.5 mt-4 min-h-8 flex-row items-center gap-2.5", sidebar ? "px-3" : "px-5")}>
        <Text className={cn("min-w-0 flex-1 text-xs font-goat-medium", muted)} numberOfLines={1}>
          {gt("Other machines")}
        </Text>
        <Text tabular className={cn("text-xs", muted)}>
          {rows.length}
        </Text>
      </View>
      {rows.map((row) => {
        const status = row.status === "needs_you" ? gt("Needs you") : gt("Running");
        const title = row.title || row.threadId;
        return (
          <Pressable
            key={row.key}
            accessibilityRole="button"
            accessibilityLabel={`${title}, ${row.machine.name}, ${status}`}
            className={cn("min-h-11 flex-row items-center gap-2.5 py-2 active:opacity-70", sidebar ? "px-3" : "px-5")}
            onPress={() => props.onSelectThread({ environmentId: row.environmentId, id: row.id })}
          >
            <View className={cn("size-[6px] rounded-full", row.status === "needs_you" ? "bg-attention" : "bg-status-online")} />
            <View className="min-w-0 flex-1">
              <Text className={cn("text-sm", sidebar ? "text-drawer-foreground" : "text-foreground")} numberOfLines={1}>
                {title}
              </Text>
              <Text className={cn("text-xs", muted)} numberOfLines={1}>
                {`${status} · ${row.machine.name}`}
              </Text>
            </View>
          </Pressable>
        );
      })}
    </View>
  );
});
