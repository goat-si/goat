import type { LiveActivity, LiveTimelineItem } from "@goat2/client/live-transcript";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { useRef, useState, type ReactElement } from "react";
import {
  Pressable,
  Text,
  View,
  type NativeScrollEvent,
  type NativeSyntheticEvent,
} from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { liveNeedsYou } from "../../state/liveTimeline";
import { LiveActivityRow } from "./LiveActivityRow";
import { LiveUtteranceRow } from "./LiveUtteranceRow";

// The person is "at the end" within this distance. Farther away, nothing moves the viewport.
const END_SLACK = 24;
const RETURN_AFTER_MS = 3000;
const key = (item: LiveTimelineItem) => item.kind + ":" + item.id;

const Gap = () => <View className="h-3" />;

function Marker(props: { readonly label: string }) {
  return (
    <Text className="self-center px-3 text-center text-xs text-foreground-muted">{props.label}</Text>
  );
}

/**
 * The whole conversation as a start-aligned, scrollable list. It follows the latest words while
 * the person is at the end and yields the moment they scroll away; a pill brings them back.
 */
export function LiveTranscriptList(props: {
  readonly items: readonly LiveTimelineItem[];
  readonly empty: ReactElement | null;
  readonly now: () => number;
  readonly onOpen: (target: NonNullable<LiveActivity["target"]>) => void;
  readonly onDecide?: (requestId: string, approve: boolean) => void;
}) {
  const gt = useSafeGT();
  const { items } = props;
  const list = useRef<LegendListRef>(null);
  const following = useRef(true);
  const dragging = useRef(false);
  const touchedAt = useRef(-RETURN_AFTER_MS);
  const lastSpoken = useRef<string | undefined>(undefined);
  const [behind, setBehind] = useState(false);
  const pin = (animated: boolean) => {
    following.current = true;
    setBehind(false);
    void list.current?.scrollToEnd({ animated });
  };
  const measure = (event: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, contentSize, layoutMeasurement } = event.nativeEvent;
    const away = contentSize.height - contentOffset.y - layoutMeasurement.height;
    if (away <= END_SLACK) {
      following.current = true;
      setBehind(false);
    } else if (dragging.current) following.current = false;
  };
  const spinning = items.findLast((item) => item.kind === "activity" && item.state === "running");
  const spoken = items.findLast((item) => item.kind === "utterance" && item.role === "user")?.id;
  return (
    <View className="flex-1">
      <LegendList
        ref={list}
        data={items}
        keyExtractor={key}
        estimatedItemSize={72}
        ItemSeparatorComponent={Gap}
        accessibilityLiveRegion="none"
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={{ flexGrow: 1, paddingHorizontal: 16, paddingVertical: 12 }}
        ListEmptyComponent={props.empty ?? undefined}
        scrollEventThrottle={32}
        onScrollBeginDrag={() => {
          dragging.current = true;
          touchedAt.current = props.now();
        }}
        onScroll={measure}
        onScrollEndDrag={(event) => {
          touchedAt.current = props.now();
          measure(event);
        }}
        onMomentumScrollEnd={(event) => {
          measure(event);
          dragging.current = false;
        }}
        onContentSizeChange={() => {
          // Speaking again means the person is back in the present.
          if (spoken !== lastSpoken.current) {
            lastSpoken.current = spoken;
            if (props.now() - touchedAt.current >= RETURN_AFTER_MS) following.current = true;
          }
          if (following.current) void list.current?.scrollToEnd({ animated: false });
          else setBehind(true);
        }}
        renderItem={({ item }) =>
          item.kind === "utterance" ? (
            <LiveUtteranceRow item={item} />
          ) : item.kind === "activity" ? (
            <LiveActivityRow
              item={item}
              spinning={item === spinning}
              onOpen={props.onOpen}
              onDecide={props.onDecide}
            />
          ) : item.marker === "target_changed" ? (
            <Marker label={gt("Now listening for {thread}", { thread: item.label ?? "" })} />
          ) : item.marker === "reconnected" ? (
            <Marker label={gt("Reconnected")} />
          ) : null
        }
      />
      {behind ? (
        <View pointerEvents="box-none" className="absolute inset-x-0 bottom-2 items-center">
          <Pressable
            accessibilityRole="button"
            onPress={() => pin(true)}
            className="h-11 flex-row items-center gap-2 rounded-full border border-border bg-card px-4 active:opacity-70"
          >
            {liveNeedsYou(items) ? (
              <>
                <View className="size-1.5 rounded-full bg-attention" />
                <Text className="text-sm font-goat-medium text-foreground">{gt("Needs your OK")}</Text>
              </>
            ) : (
              <Text className="text-sm font-goat-medium text-foreground">{gt("Jump to latest")}</Text>
            )}
          </Pressable>
        </View>
      ) : null}
    </View>
  );
}
