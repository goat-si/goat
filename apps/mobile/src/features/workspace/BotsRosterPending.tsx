import { useEffect, useState, type ReactNode } from "react";
import { Pressable, View, useWindowDimensions } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useAppActive } from "../../lib/appState";

/** An empty roster with nothing in progress says it did not answer after this long. */
export const ROSTER_IDLE_DEADLINE_MS = 3_000;
/** While a machine is still connecting: one full connection attempt (the supervisor's setup cap). */
export const ROSTER_CONNECTING_DEADLINE_MS = 45_000;

/**
 * Bound an empty screen even if owner discovery never completes. A bot list read, or its automatic
 * retry, that is still ahead pauses the deadline: the roster bounds those itself and reports their
 * failure. A connection being made only lengthens it, since a supervisor may keep reconnecting, and
 * however often connecting starts and stops, nothing but a read outlasts one full connection attempt
 * from the moment the screen began waiting.
 */
export function useRosterDeadline(
  waiting: boolean,
  progress: { readonly reading?: boolean; readonly connecting?: boolean } = {},
) {
  const counting = waiting && progress.reading !== true;
  const deadlineMs = progress.connecting === true ? ROSTER_CONNECTING_DEADLINE_MS : ROSTER_IDLE_DEADLINE_MS;
  const [expired, setExpired] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- One timer for the active empty roster.
  useEffect(() => {
    if (!counting) { setExpired(false); return; }
    setExpired(false);
    const timer = setTimeout(() => setExpired(true), deadlineMs);
    return () => clearTimeout(timer);
  }, [counting, deadlineMs]);
  const [overall, setOverall] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- One bound for the whole empty wait, kept across connecting changes.
  useEffect(() => {
    if (!waiting) { setOverall(false); return; }
    const timer = setTimeout(() => setOverall(true), ROSTER_CONNECTING_DEADLINE_MS);
    return () => clearTimeout(timer);
  }, [waiting]);
  return counting && (expired || overall);
}

/** A single deadline owned by the visible waiting state. Never delays data or user actions. */
export function RosterWait({ delay, children }: { delay: number; children: ReactNode }) {
  const active = useAppActive();
  return !active ? null : delay === 0 ? children : (
    <DelayedNotice key={delay} delay={delay}>{children}</DelayedNotice>
  );
}

function DelayedNotice({ delay, children }: { delay: number; children: ReactNode }) {
  const [shown, setShown] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- A short refresh must not flash a notice or leave a timer after unmount.
  useEffect(() => {
    const timer = setTimeout(() => setShown(true), delay);
    return () => clearTimeout(timer);
  }, [delay]);
  return shown ? children : null;
}

export function RosterSyncStatus() {
  const gt = useSafeGT();
  return (
    <Text accessibilityLiveRegion="polite" className="px-5 py-2 text-center text-[13px] text-foreground-muted">
      {gt("Syncing your bots and recent activity.")}
    </Text>
  );
}

export function RosterRefreshNotice(props: {
  failure: string | null | undefined;
  retry: (() => void) | null;
}) {
  const gt = useSafeGT();
  return (
    <RosterWait delay={props.failure ? 0 : 200}>
      <View testID="bots-roster-notice" accessibilityLiveRegion="polite" className="mx-5 flex-row items-center gap-2">
        <Text className="flex-1 py-2 text-sm text-foreground-muted">
          {props.failure ?? gt("Syncing your bots and recent activity.")}
        </Text>
        {props.retry ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Try again")}
            onPress={props.retry}
            className="min-h-12 min-w-12 justify-center px-2"
          >
            <Text className="text-sm text-foreground">{gt("Try again")}</Text>
          </Pressable>
        ) : null}
      </View>
    </RosterWait>
  );
}

/** Same wrapping grid as the roster. Keep only bounded counts while ownership is unknown. */
export function BotsRosterPending({ pinned, rows, more }: { pinned: number; rows: number; more: boolean }) {
  const { fontScale } = useWindowDimensions();
  const scale = fontScale > 0 ? fontScale : 1;
  const nameHeight = Math.ceil(17 * scale);
  const subtitleHeight = Math.ceil(16 * scale);
  const unpinHeight = Math.max(48, nameHeight + 10);
  return (
    <View testID="bots-roster-pending">
      <View accessibilityElementsHidden importantForAccessibility="no-hide-descendants" pointerEvents="none">
        <View className="mb-5 flex-row flex-wrap items-start justify-around gap-y-4 px-4 pt-3">
          {Array.from({ length: pinned }, (_, slot) => (
            <View key={slot} testID="bots-pending-tile" className="w-[31%] min-w-[96px] max-w-[112px] items-center">
              <View className="size-[66px] rounded-full bg-subtle-strong" />
              <View className="mt-2.5 justify-center" style={{ height: nameHeight }}>
                <View className="h-3 w-14 rounded-full bg-subtle" />
              </View>
              {slot > 0 ? (
                <View className="mt-1 justify-center" style={{ height: unpinHeight }}>
                  <View className="h-9 w-16 rounded-full bg-subtle" />
                </View>
              ) : pinned === 1 && !rows ? (
                <View className="mt-0.5 justify-center" style={{ height: subtitleHeight }}>
                  <View className="h-2 w-20 rounded-full bg-subtle" />
                </View>
              ) : null}
            </View>
          ))}
        </View>
        {rows > 0 ? (
          <View className="mb-4">
            <View className="ml-5 justify-center" style={{ height: subtitleHeight + 4 }}>
              <View className="h-3 w-12 rounded-full bg-subtle" />
            </View>
            {Array.from({ length: rows }, (_, row) => (
              <View key={row} testID="bots-pending-row" className="min-h-[64px] flex-row items-center gap-3.5 px-5"
                style={{ height: 28 + Math.ceil(20 * scale) + subtitleHeight }}>
                <View className="size-[34px] rounded-full bg-subtle-strong" />
                <View className="flex-1 gap-2">
                  <View className="h-3 w-1/3 rounded-full bg-subtle-strong" />
                  <View className="h-3 w-2/3 rounded-full bg-subtle" />
                </View>
              </View>
            ))}
            {more ? <View className="mt-2 h-12" /> : null}
          </View>
        ) : null}
      </View>
      <RosterSyncStatus />
    </View>
  );
}
