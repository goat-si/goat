import { View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { Button } from "../../components/ui/Button";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";

export const SCROLL_UP_LOAD_TRIGGER_OFFSET = 80;
export const SCROLL_UP_LOAD_RESET_OFFSET = 160;
export const SCROLL_UP_MIN_OVERFLOW = 40;

export interface ScrollUpLoadEarlierInput {
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly userScrolling: boolean;
  readonly isAtEnd: boolean;
  readonly contentOffsetY: number;
  readonly anchorTopInset: number;
  readonly contentHeight: number;
  readonly viewportHeight: number;
  readonly alreadyTriggeredForDwell: boolean;
}

export function shouldTriggerScrollUpLoadEarlier(input: ScrollUpLoadEarlierInput): boolean {
  if (
    !input.hasMoreHistory ||
    input.loading ||
    input.error !== null ||
    !input.userScrolling ||
    input.isAtEnd ||
    input.alreadyTriggeredForDwell
  ) {
    return false;
  }
  if (input.contentHeight <= input.viewportHeight + SCROLL_UP_MIN_OVERFLOW) {
    return false;
  }
  return input.contentOffsetY + input.anchorTopInset <= SCROLL_UP_LOAD_TRIGGER_OFFSET;
}

export function shouldResetScrollUpLoadEarlierDwell(input: {
  readonly contentOffsetY: number;
  readonly anchorTopInset: number;
}): boolean {
  return input.contentOffsetY + input.anchorTopInset > SCROLL_UP_LOAD_RESET_OFFSET;
}

/**
 * The timeline's top edge belongs to Load earlier while earlier history remains or is loading;
 * only once the conversation's start is on screen does a pull there refresh instead.
 */
export function conversationStartLoaded(history: ThreadFeedHistoryControls | undefined): boolean {
  return history === undefined || (!history.hasMoreHistory && !history.loading);
}

export interface ThreadFeedHistoryControls {
  readonly cursor?: string | null;
  readonly hasMoreHistory: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onLoadEarlier: () => void;
  /** Loads earlier history down to the entry, in one request. */
  /** Resolves whether that load brought history in; a failure ends a message jump. */
  readonly onLoadThrough: (entryId: string) => Promise<boolean>;
}

/**
 * The top of a feed with earlier history. Scrolling up loads it by itself (useThreadFeedHistoryAndEndPin, and
 * useGoatBotEarlierHistory in a Bot chat), so this stays quiet: a spinner while a page loads, the error with one
 * Retry after a failure, and Load earlier as the fallback for a feed too short to scroll and for screen readers.
 * The slot keeps one minimum height across idle and loading, so the rows below do not move when a page starts.
 */
export function ThreadFeedLoadEarlierControl(props: ThreadFeedHistoryControls) {
  const gt = useSafeGT();
  if (!props.hasMoreHistory && props.error === null) {
    return null;
  }
  const loadingLabel = gt("Loading earlier activity…");
  return (
    <View className="mb-3 min-h-9 items-center justify-center px-2">
      {props.loading ? (
        <View
          className="flex-row items-center gap-2"
          accessible
          accessibilityRole="progressbar"
          accessibilityLabel={loadingLabel}
        >
          <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
          <Text className="text-xs text-icon-subtle">{loadingLabel}</Text>
        </View>
      ) : props.error === null ? (
        <View className="self-center">
          <Button
            label={gt("Load earlier activity")}
            tone="text"
            accessibilityLabel={gt("Load earlier activity")}
            onPress={props.onLoadEarlier}
            icon="chevron.up"
          />
        </View>
      ) : null}
      {/* Mounted with the control so TalkBack announces an error line when it appears. */}
      <View collapsable={false} accessibilityLiveRegion="polite">
        {props.error !== null ? (
          <Text className="text-center text-xs text-icon-subtle">{props.error}</Text>
        ) : null}
      </View>
      {props.error !== null && props.hasMoreHistory && !props.loading ? (
        <View className="mt-1.5 self-center">
          <Button
            label={gt("Retry")}
            tone="secondary"
            accessibilityLabel={gt("Retry loading earlier activity")}
            onPress={props.onLoadEarlier}
          />
        </View>
      ) : null}
    </View>
  );
}
