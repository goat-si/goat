import { EXPANDABLE_ROW_MIN_HEIGHT } from "../work-log-layout";
import { Platform } from "react-native";

export const WIDE_MARKDOWN_BLOCK_OPTIONS = {
  // iOS blockquotes and selectable text measure separately; definite bubble width matches UIKit's drawing width.
  includeBlockquotes: Platform.OS === "ios",
  includeOrderedLists: Platform.OS === "android",
} as const;

export const TURN_FOLD_HEIGHT = EXPANDABLE_ROW_MIN_HEIGHT + 3.5;
export const FEED_PADDING_TOP = 12;
export const VIEWED_IMAGE_GAP = 8;
// Rows re-measure within a commit or two of a width change. LegendList also defers imperative
// scrolls for 100ms after it compensates a size change, and a deferred restore could land
// under a drag that starts meanwhile.
export const FEED_REFLOW_SETTLE_MS = 200;
// A fold resizes the feed in steps about 200ms apart. Holding the place taken at the first step
// across all of them keeps a passing moment off the end from re-anchoring the rest to a row.
export const FEED_REFLOW_HOLD_MS = 600;
// Rows a return landing brings into view re-measure for a few frames; follow the end until they settle.
export const FEED_RETURN_HOLD_MS = 600;
export const USER_BUBBLE_HORIZONTAL_PADDING = 3.5 * 3.5;
export const ASSISTANT_ROW_HORIZONTAL_PADDING = 3.5;
