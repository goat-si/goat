import { toServerClock } from "@goat/client-runtime/clock";
import type { EnvironmentId } from "@goat/contracts";
import { formatWorkingDurationLabel } from "@goat/client-runtime/state/models";
import { createContext, use } from "react";
import { Platform, Text as NativeText } from "react-native";

import { useVisibleSecondClock } from "./use-visible-second-clock";

/**
 * Whether the list pane is shown: on iPad sidebar it stays on screen while its route loses focus
 * to an open thread, and on iPhone it tracks workspace tab visibility so hidden tabs pause clocks.
 * Undefined when a caller lets navigation focus decide.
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
        style={{
          fontFamily: Platform.OS === "ios" ? "System" : "sans-serif",
          fontWeight: "700",
          fontVariant: ["tabular-nums"],
        }}
      >
        {formatWorkingDurationLabel(
          (props.environmentId === undefined ? nowMs : toServerClock(props.environmentId, nowMs)) -
            startedAtMs,
        )}
      </NativeText>
    </>
  );
}
