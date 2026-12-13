import type { EnvironmentId, OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import {
  computerUseObservedTarget,
  type ComputerUseRun,
  type ComputerUseRunStatus,
} from "@goat2/client/work-log";
import {
  computerUseItemResult,
  computerUseNeedsResultDetail,
} from "@goat2/client-runtime/work-log/computer-use";
import { turnItemNeedsDetailFetch } from "@goat2/client-runtime/work-log/item-detail";
import { useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { localizeComputerUseStatus } from "../../components/ui/statusLabels";
import { useSafeGT } from "../../i18n/safeGT";
import { useTurnItemDetail } from "../../state/queries";
import { MobileComputerUseEmergencyStop } from "./MobileComputerUseEmergencyStop";
import { ThreadComputerUseHistory } from "./ThreadComputerUseHistory";

const STATUS_CLASS = {
  running: "text-foreground-muted",
  succeeded: "text-adaptive-emerald-600-400",
  unsettled: "text-warning-foreground",
  failed: "text-adaptive-rose-600-400",
  denied: "text-warning-foreground",
  stopped: "text-foreground-muted",
} as const satisfies Record<ComputerUseRunStatus, string>;

/**
 * An expanded computer-use call's status and target. The row's own gallery shows the screenshots
 * its result gave the model, so a collapsed row stays one line.
 */
export function ThreadComputerUseCard(props: {
  readonly run: ComputerUseRun;
  readonly status: ComputerUseRunStatus | null;
  readonly row: OrchestrationV2ProjectedTurnItem;
  readonly environmentId: EnvironmentId;
}) {
  const gt = useSafeGT();
  const wireOutput = props.row.item.type === "dynamic_tool" ? props.row.item.output : undefined;
  const detail = useTurnItemDetail(
    computerUseNeedsResultDetail(props.run, wireOutput) && turnItemNeedsDetailFetch(props.row.item)
      ? { environmentId: props.environmentId, row: props.row }
      : null,
  );
  const fetched = detail.data?.item;
  const item = fetched?.type === props.row.item.type ? fetched : props.row.item;
  const target =
    (item.type === "dynamic_tool" ? computerUseObservedTarget(item.output) : null) ??
    props.run.target;
  const { status, note } = computerUseItemResult(
    props.run,
    props.status,
    wireOutput,
    fetched?.type === "dynamic_tool" ? fetched.output : undefined,
  );
  const threadScopeKey = `${props.environmentId}:${props.row.sourceThreadId}`;
  const [stoppedThreadScopeKey, setStoppedThreadScopeKey] = useState<string | null>(null);
  const stoppedFromMobile = stoppedThreadScopeKey === threadScopeKey;
  if (status === null && target === null) return null;
  // A per-run `status === "stopped"` is not a host-wide emergency stop; only an explicit
  // mobile stop acknowledgement or host `computer_use_state` broadcast enters emergency-stopped UI.
  const isRunning = status === "running" && !stoppedFromMobile;
  return (
    <View className="ml-7 gap-1.5 pb-1.5">
      <View className="flex-row items-center gap-2">
        {status === null ? null : (
          <Text className={`font-goat-medium text-xs ${STATUS_CLASS[status]}`}>
            {localizeComputerUseStatus(status, gt)}
          </Text>
        )}
        {target === null ? null : (
          <Text numberOfLines={1} className="min-w-0 flex-1 text-xs text-foreground-muted">
            {target}
          </Text>
        )}
      </View>
      {note === null ? null : <Text className="text-xs text-foreground-muted">{note}</Text>}
      <MobileComputerUseEmergencyStop
        key={threadScopeKey}
        environmentId={props.environmentId}
        threadId={props.row.sourceThreadId}
        active={isRunning}
        emergencyStopped={stoppedFromMobile}
        reason={stoppedFromMobile ? note : null}
        onStopped={() => setStoppedThreadScopeKey(threadScopeKey)}
      />
      <ThreadComputerUseHistory
        key={`${props.environmentId}:${props.row.sourceThreadId}`}
        environmentId={props.environmentId}
        threadId={props.row.sourceThreadId}
      />
    </View>
  );
}
