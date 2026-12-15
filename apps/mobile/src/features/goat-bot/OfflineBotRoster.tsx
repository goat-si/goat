import { MAIN_BOT_ID, type EnvironmentId } from "@goat2/contracts";
import type { ReactNode } from "react";
import { Platform, Pressable, ScrollView, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { MobileBotProfileAvatar } from "./MobileBotProfileAvatar";
import { useOfflineBotSummary, type OfflineBotSummary } from "./useOfflineBotSummary";

const timeFormat = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const dateTimeFormat = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});

function asOf(readAt: number, gt: SafeGTFn): string {
  const read = new Date(readAt);
  const format = read.toDateString() === new Date().toDateString() ? timeFormat : dateTimeFormat;
  return gt("As of {time}", { time: format.format(read) });
}

export default function OfflineBotRoster(props: {
  readonly header?: ReactNode;
  readonly environmentId: EnvironmentId | null;
  readonly visible: boolean;
  readonly computer: string | null;
  readonly snapshot?: OfflineBotSummary | null;
  readonly connected?: boolean;
  readonly profiles?: NonNullable<OfflineBotSummary["bots"]>["data"] | undefined;
  readonly openBot: (
    botId: string,
    summaryEnvironmentId: EnvironmentId | null,
  ) => (() => void) | undefined;
}) {
  const gt = useSafeGT();
  const offline = useOfflineBotSummary(props.environmentId, props.visible && !props.snapshot);
  const summary = props.snapshot ?? offline;
  const insets = useSafeAreaInsets();
  const bottomClearance =
    Math.max(insets.bottom, useWorkspaceTabs()?.bottomClearance ?? 0) -
    (Platform.OS === "ios" ? insets.bottom : 0);
  const asks = summary?.asks ?? null;
  const bots = summary?.bots ?? null;
  const counts = new Map<string, number>();
  for (const ask of asks?.data.asks ?? []) counts.set(ask.botId, (counts.get(ask.botId) ?? 0) + 1);
  const hasMore = asks !== null && (asks.data.truncated || asks.data.total > asks.data.asks.length);
  const rows = props.profiles ?? bots?.data ?? [];
  const computer = props.profiles ? props.environmentId : (summary?.environmentId ?? null);
  const main = rows.find((row) => row.role === "main");
  return (
    <ScrollView
      className="flex-1 bg-screen"
      contentInsetAdjustmentBehavior="automatic"
      contentContainerStyle={{ paddingBottom: bottomClearance }}
    >
      {props.header}
      {props.connected && asks === null ? null : (
        <View className="mx-4 my-2 rounded-2xl bg-goat-bot-message px-4 py-3">
          {asks === null ? (
            <Text className="text-foreground-muted">
              {gt("Needs you · unavailable while {computer} is offline", {
                computer: props.computer ?? gt("its computer"),
              })}
            </Text>
          ) : (
            <>
              <Text className="font-semibold text-foreground">
                {gt("Needs you · {count}", {
                  count: `${asks.data.total}${asks.data.truncated ? "+" : ""}`,
                })}
              </Text>
              <Text className="text-xs text-foreground-muted">{asOf(asks.readAt, gt)}</Text>
            </>
          )}
        </View>
      )}
      {bots === null ? null : (
        <Text className="mx-4 mt-2 text-xs text-foreground-muted">
          {props.connected
            ? asOf(bots.readAt, gt)
            : gt("Offline · {time}", { time: asOf(bots.readAt, gt) })}
        </Text>
      )}
      <OfflineBotRow
        name={main?.name ?? "GOAT Bot"}
        environmentId={computer}
        row={main}
        count={counts.get(main?.botId ?? MAIN_BOT_ID)}
        hasMore={hasMore}
        onPress={props.openBot(MAIN_BOT_ID, computer)}
      />
      {rows
        .filter((row) => row.role === "member")
        .map((row) => (
          <OfflineBotRow
            key={row.botId}
            name={row.name}
            environmentId={computer}
            row={row}
            count={counts.get(row.botId)}
            hasMore={hasMore}
            onPress={props.openBot(row.botId, computer)}
          />
        ))}
    </ScrollView>
  );
}

function OfflineBotRow(props: {
  readonly environmentId: EnvironmentId | null;
  readonly name: string;
  readonly row?: NonNullable<OfflineBotSummary["bots"]>["data"][number] | undefined;
  readonly count?: number | undefined;
  readonly hasMore: boolean;
  readonly onPress?: (() => void) | undefined;
}) {
  const gt = useSafeGT();
  const content = (
    <>
      <MobileBotProfileAvatar profile={props.row} environmentId={props.environmentId} state="sleeping" size={40} />
      <Text className="flex-1 text-base font-semibold text-foreground">{props.name}</Text>
      {props.count === undefined ? null : (
        <Text className="text-sm text-foreground-muted">
          {gt("{count} waiting", {
            count: `${props.count}${props.hasMore ? "+" : ""}`,
          })}
        </Text>
      )}
    </>
  );
  const className = "mx-4 min-h-[52px] flex-row items-center gap-3 px-4 py-2";
  return props.onPress ? (
    <Pressable accessibilityRole="button" className={className} onPress={props.onPress}>
      {content}
    </Pressable>
  ) : (
    <View className={className}>{content}</View>
  );
}
