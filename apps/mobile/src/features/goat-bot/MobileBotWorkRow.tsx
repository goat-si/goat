import {
  goatBotRowPullRequests,
  type GoatBotRowPullRequestChip,
} from "@goat2/client-runtime/goatBot";
import type { BotThreadRow } from "@goat2/contracts";
import { Pressable, Text, View } from "react-native";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { MobileBotMetaChip, MobileBotSvgIcon } from "./MobileBotSvgChips";
import {
  localizedMorePullRequests,
  localizedPullRequestName,
  localizedPullRequestState,
  localizedRowTime,
  localizedWorkKind,
} from "./mobileBotTaskCopy";
import { mobileBotTaskStatus, type MobileTaskChips } from "./mobileBotTaskStatus";
import { useMobileRowTime } from "./useMobileRowTime";

type TaskRow = Extract<BotThreadRow, { kind: "task" }>;
type Section = "running" | "waiting" | "finished";

/** Pull request chips VoiceOver names; the rest are counted. */
const SPOKEN_VISIBLE_PULL_REQUESTS = 2;
/** Compact single-line PR chip count shown inline on row 2 so rows never wrap onto a 3rd line. */
const COMPACT_VISIBLE_PULL_REQUESTS = 1;
const CHIP_TEXT_CLASS: Record<GoatBotRowPullRequestChip["state"], string> = {
  open: "text-pr-open",
  merged: "text-pr-merged",
  closed: "text-pr-closed",
  unknown: "text-foreground-muted",
};

/**
 * The words a task row says and VoiceOver reads: title, status, how long ago, unread and pinned,
 * its kind, then each pull request shown and how many more there are, all in the person's language.
 */
export function mobileBotTaskLabel(
  row: TaskRow,
  chips: MobileTaskChips,
  gt: SafeGTFn,
  spoken = "",
  workKind: "coding" | "chore" | null = null,
): string {
  const pullRequests = goatBotRowPullRequests(row, SPOKEN_VISIBLE_PULL_REQUESTS);
  return [
    row.task.title,
    mobileBotTaskStatus(row, chips, gt),
    ...(spoken ? [spoken] : []),
    ...(row.unread ? [gt("Unread")] : []),
    ...(row.view.pinnedAt ? [gt("Pinned")] : []),
    ...(workKind ? [localizedWorkKind(workKind, gt)] : []),
    ...pullRequests.chips.map((chip) => localizedPullRequestName(chip, gt)),
    ...(pullRequests.more > 0 ? [localizedMorePullRequests(pullRequests.more, gt)] : []),
  ].join(", ");
}

/**
 * A Home work row's opening control. Its pull requests are words inside the control, not links:
 * the row opens as before, and the links stay in the task and its threads.
 */
export function MobileBotWorkRow(props: {
  readonly row: TaskRow;
  readonly section: Section;
  readonly chips: MobileTaskChips;
  /** Home is shown and the app active; otherwise the time does not follow the clock. */
  readonly ticking: boolean;
  readonly openable: boolean;
  readonly actions: ReadonlyArray<{ readonly name: string; readonly label: string }>;
  readonly onAction: (name: string) => void;
  readonly onPress: () => void;
  /** Set by the row menu on Android, where a long press opens the row's actions. */
  readonly onLongPress?: () => void;
  /** Optional coding/chore kind derived from the task's child threads. */
  readonly workKind?: "coding" | "chore" | null | undefined;
  /** Distinct remote host names running work for this task, if any. */
  readonly remoteHosts?: ReadonlyArray<string> | undefined;
}) {
  const { row, section } = props;
  const gt = useSafeGT();
  const time = localizedRowTime(useMobileRowTime(row.lastActivityAt, props.ticking).text, gt);
  const pullRequests = goatBotRowPullRequests(row, COMPACT_VISIBLE_PULL_REQUESTS);
  const primaryChip = pullRequests.chips[0] ?? null;
  const primaryHost = (props.remoteHosts ?? [])[0] ?? null;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={mobileBotTaskLabel(row, props.chips, gt, time.spoken, props.workKind ?? null)}
      accessibilityActions={props.actions}
      onAccessibilityAction={(event) => props.onAction(event.nativeEvent.actionName)}
      accessibilityState={{ disabled: !props.openable }}
      disabled={!props.openable}
      className="min-h-[44px] flex-1 flex-row items-center gap-2.5 py-1.5"
      onPress={props.onPress}
      {...(props.onLongPress ? { onLongPress: props.onLongPress } : {})}
    >
      {section === "running" ? (
        <View className="h-2 w-2 shrink-0 rounded-full bg-attention" />
      ) : (
        <MobileBotSvgIcon
          name={section === "waiting" ? "alert-circle" : "check-circle"}
          size={15}
          colorClassName={
            section === "waiting" ? "accent-warning-foreground" : "accent-icon-muted"
          }
        />
      )}
      <View className="min-w-0 flex-1 gap-0.5">
        <View className="min-w-0 flex-row items-center gap-1.5">
          <Text numberOfLines={1} ellipsizeMode="tail" className="min-w-0 flex-1 text-foreground">
            {row.task.title}
          </Text>
          {primaryHost ? (
            <MobileBotMetaChip
              icon="server"
              label={primaryHost}
              className="max-w-[124px] shrink-0 flex-row items-center gap-1 rounded-full border border-border bg-grouped-card px-2 py-0.5"
            />
          ) : null}
        </View>
        <View className="min-w-0 flex-row flex-nowrap items-center gap-1.5 overflow-hidden">
          {row.view.pinnedAt ? (
            <MobileBotSvgIcon name="pin" size={13} colorClassName="accent-icon-muted" />
          ) : null}
          {row.unread ? (
            <View
              accessibilityElementsHidden
              className="h-2 w-2 shrink-0 rounded-full bg-attention"
            />
          ) : null}
          <Text numberOfLines={1} className="shrink text-xs text-foreground-muted">
            {mobileBotTaskStatus(row, props.chips, gt)}
            {time.text ? ` · ${time.text}` : ""}
            {row.unread ? ` · ${gt("Unread")}` : ""}
          </Text>
          {props.workKind ? (
            <MobileBotMetaChip
              icon={props.workKind === "coding" ? "code" : "briefcase"}
              label={localizedWorkKind(props.workKind, gt)}
              className="shrink-0 flex-row items-center gap-1 rounded-full border border-border bg-grouped-card px-2 py-0.5"
            />
          ) : null}
          {primaryChip !== null || pullRequests.more > 0 ? (
            // The row label above already says each pull request; these compact chips stay inline on row 2.
            <View
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              className="shrink-0 flex-row flex-nowrap items-center gap-1"
            >
              {primaryChip !== null ? (
                <MobileBotMetaChip
                  key={primaryChip.key}
                  label={
                    pullRequests.more === 0 && primaryChip.state !== "unknown"
                      ? `${primaryChip.text} ${localizedPullRequestState(primaryChip.state, gt)}`
                      : primaryChip.text
                  }
                  className="max-w-[140px] shrink-0 flex-row items-center rounded-full border border-border bg-grouped-card px-2 py-0.5"
                  textClassName={`shrink text-xs ${CHIP_TEXT_CLASS[primaryChip.state]}`}
                />
              ) : null}
              {pullRequests.more > 0 ? (
                <Text numberOfLines={1} className="shrink-0 text-xs text-foreground-muted">
                  {primaryChip !== null
                    ? `+${pullRequests.more}`
                    : gt("+{count} more", { count: pullRequests.more })}
                </Text>
              ) : null}
            </View>
          ) : null}
        </View>
      </View>
    </Pressable>
  );
}
