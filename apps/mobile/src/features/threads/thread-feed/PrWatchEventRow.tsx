// A pull request watch update (goat2-host-core core/pr_watch.rs) as one quiet event row: a single line that opens to
// each pull request's status and its failing checks or comments with their links, never a person's bubble and never
// the agent's instructions. Same design as the web row (apps/web/src/v1/seam/components/chat/PrWatchEventRow.tsx).
import type { PrWatchEvent, PrWatchItem, PrWatchWake } from "@goat2/client";
import * as Haptics from "expo-haptics";
import { Pressable, View, type ColorValue } from "react-native";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { ThreadDisclosureChevron } from "../thread-work-log";
import { WorkLogIconSlot, WorkLogLabel, WorkLogPressable } from "../work-log-layout";
import { prWatchEventLabel, prWatchStatusLabel, prWatchSummaryLabel } from "./prWatchLabels";

function EventLines(props: {
  readonly events: ReadonlyArray<PrWatchEvent>;
  readonly gt: SafeGTFn;
  readonly iconSubtleColor: ColorValue;
  readonly onOpenLink: (url: string) => void;
}) {
  return props.events.map((event, index) => (
    <View key={index} className="gap-0.5">
      <Text className="text-sm text-foreground-muted">
        {prWatchEventLabel(event, props.gt)}
        {event.commit ? <Text className="text-xs text-foreground-tertiary">{`  ${event.commit}`}</Text> : null}
      </Text>
      {event.details.map((detail, detailIndex) => (
        <View key={detailIndex} className="flex-row items-start gap-1.5 pl-3">
          <Text numberOfLines={3} className="min-w-0 flex-1 text-xs text-foreground-tertiary">
            {detail.text}
          </Text>
          {detail.url ? (
            <Pressable
              accessibilityRole="link"
              accessibilityLabel={props.gt("Open link")}
              hitSlop={8}
              onPress={() => props.onOpenLink(detail.url ?? "")}
            >
              <SymbolView name="arrow.up.right" size={11} tintColor={props.iconSubtleColor} type="monochrome" />
            </Pressable>
          ) : null}
        </View>
      ))}
    </View>
  ));
}

function ItemDetails(props: {
  readonly item: PrWatchItem;
  readonly gt: SafeGTFn;
  readonly iconSubtleColor: ColorValue;
  readonly onOpenLink: (url: string) => void;
}) {
  const { item, gt } = props;
  const fresh = item.events.filter((event) => !event.earlier);
  const earlier = item.events.filter((event) => event.earlier);
  const terminal = item.status === "merged" || item.status === "closed";
  return (
    <View className="gap-1">
      <View className="flex-row flex-wrap items-center gap-1.5">
        <Pressable
          accessibilityRole="link"
          accessibilityLabel={gt("Open pull request #{number}", { number: item.number })}
          hitSlop={6}
          onPress={() => props.onOpenLink(item.url)}
        >
          <Text className="font-goat-medium text-sm tabular-nums text-foreground">{`#${item.number}`}</Text>
        </Pressable>
        <View className="rounded-md bg-subtle px-1.5 py-0.5">
          <Text className="font-goat-medium text-2xs text-foreground-muted">
            {prWatchStatusLabel(item.status, gt)}
          </Text>
        </View>
        {item.stoppedWatching && !terminal ? (
          <Text className="text-xs text-foreground-tertiary">{gt("GOAT stopped watching")}</Text>
        ) : null}
      </View>
      {fresh.length > 0 ? (
        <View className="gap-1 pl-1">
          <EventLines events={fresh} gt={gt} iconSubtleColor={props.iconSubtleColor} onOpenLink={props.onOpenLink} />
        </View>
      ) : null}
      {earlier.length > 0 ? (
        <View className="gap-1 pl-1 opacity-80">
          <Text className="text-xs text-foreground-tertiary">{gt("Earlier")}</Text>
          <EventLines events={earlier} gt={gt} iconSubtleColor={props.iconSubtleColor} onOpenLink={props.onOpenLink} />
        </View>
      ) : null}
    </View>
  );
}

export function PrWatchEventRow(props: {
  readonly wake: PrWatchWake;
  readonly timestampLabel: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly onOpenLink: (url: string) => void;
  readonly iconSubtleColor: ColorValue;
}) {
  const gt = useSafeGT();
  const summary = prWatchSummaryLabel(props.wake, gt);
  return (
    <View className="mb-3 mt-1">
      <WorkLogPressable
        expandable
        accessibilityRole="button"
        accessibilityLabel={summary}
        accessibilityState={{ expanded: props.expanded }}
        onPress={() => {
          void Haptics.selectionAsync();
          props.onToggle();
        }}
      >
        <WorkLogIconSlot>
          <SymbolView name="arrow.triangle.pull" size={14} tintColor={props.iconSubtleColor} type="monochrome" />
        </WorkLogIconSlot>
        <WorkLogLabel>{summary}</WorkLogLabel>
        <Text className="shrink-0 font-goat-medium text-xs tabular-nums text-foreground-tertiary">
          {props.timestampLabel}
        </Text>
        <ThreadDisclosureChevron
          expanded={props.expanded}
          collapsedDirection="right"
          size={11}
          tintColor={props.iconSubtleColor}
        />
      </WorkLogPressable>
      {props.expanded ? (
        <View className="gap-2.5 pb-1 pl-8 pr-1 pt-0.5">
          {props.wake.items.map((item, index) => (
            <ItemDetails
              key={`${item.number}:${index}`}
              item={item}
              gt={gt}
              iconSubtleColor={props.iconSubtleColor}
              onOpenLink={props.onOpenLink}
            />
          ))}
        </View>
      ) : null}
    </View>
  );
}
