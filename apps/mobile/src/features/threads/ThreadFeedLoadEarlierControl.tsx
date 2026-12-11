import { View } from "react-native";

import { Button } from "../../components/ui/Button";
import { AppText as Text } from "../../components/ui/AppText";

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

export function ThreadFeedLoadEarlierControl(props: ThreadFeedHistoryControls) {
  if (!props.hasMoreHistory && props.error === null) {
    return null;
  }
  const buttonLabel = props.loading
    ? "Loading earlier activity…"
    : props.error !== null
      ? "Retry loading earlier activity"
      : "Load earlier activity";
  return (
    <View className="mb-3 items-center px-2">
      {props.hasMoreHistory ? (
        <View className="self-center">
          <Button
            label={buttonLabel}
            tone="secondary"
            accessibilityLabel={
              props.error !== null ? "Retry loading earlier activity" : "Load earlier activity"
            }
            disabled={props.loading}
            onPress={props.onLoadEarlier}
            icon="chevron.up"
            loading={props.loading}
          />
        </View>
      ) : null}
      {/* Mounted with the control so TalkBack announces an error line when it appears. */}
      <View collapsable={false} accessibilityLiveRegion="polite">
        {props.error !== null ? (
          <Text
            className={`text-center text-xs text-icon-subtle ${props.hasMoreHistory ? "mt-1.5" : ""}`}
          >
            {props.error}
          </Text>
        ) : null}
      </View>
    </View>
  );
}
