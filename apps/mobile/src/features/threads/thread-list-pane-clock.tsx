import { toServerClock } from "@goat2/client/clock";
import type { EnvironmentId } from "@goat2/contracts";
import { formatWorkingDurationLabel } from "@goat2/client-runtime/state/models";
import { createContext, use } from "react";
import { Platform, Text as NativeText } from "react-native";

import { useVisibleSecondClock } from "./use-visible-second-clock";

export { THREAD_LIST_ROW_VIEWABILITY_CONFIG } from "./thread-list-row-visibility";

/**
 * Whether the list pane is shown, for the iPad sidebar: it stays on screen while its route loses
 * focus to an open thread, and stays mounted when hidden. Undefined elsewhere, where focus decides.
 */
export const ThreadListPaneVisibleContext = createContext<boolean | undefined>(undefined);

/** Elapsed time after a Working or Waiting label. */
export function ThreadListV2Duration(props: {
  readonly startedAt: string | null;
  readonly environmentId?: EnvironmentId;
}) {
  const startedAtMs = Date.parse(props.startedAt ?? "");
  const nowMs = useVisibleSecondClock(Number.isFinite(startedAtMs), {
    paneVisible: use(ThreadListPaneVisibleContext),
  });
  if (!Number.isFinite(startedAtMs)) return null;
  return (
    <>
      {" "}
      <NativeText
        style={
          Platform.OS === "android"
            ? {
                fontFamily: "sans-serif",
                fontWeight: "700",
                fontVariant: ["tabular-nums"],
                includeFontPadding: false,
                lineHeight: 17,
              }
            : {
                fontFamily: "System",
                fontWeight: "700",
                fontVariant: ["tabular-nums"],
              }
        }
      >
        {formatWorkingDurationLabel(
          (props.environmentId === undefined ? nowMs : toServerClock(props.environmentId, nowMs)) -
            startedAtMs,
        )}
      </NativeText>
    </>
  );
}
