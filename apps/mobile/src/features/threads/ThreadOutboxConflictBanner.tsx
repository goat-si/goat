import { useState } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import type { QueuedThreadMessage, ThreadOutboxConflictResolution } from "../../state/thread-outbox-model";
import { resolveOutboxMessageConflict } from "../../state/threadOutboxConflicts";

export interface ThreadOutboxConflictBannerProps {
  readonly message: QueuedThreadMessage;
  readonly onResolve?: (resolution: ThreadOutboxConflictResolution) => Promise<void> | void;
}

/**
 * Conflict resolution banner for queued outbox items whose delivery conflicted or had an
 * uncertain host outcome. Lets the user explicitly send anyway or discard the pending copy.
 */
export function ThreadOutboxConflictBanner(props: ThreadOutboxConflictBannerProps) {
  const gt = useSafeGT();
  const [pendingAction, setPendingAction] = useState<ThreadOutboxConflictResolution | null>(null);
  const reason =
    props.message.conflict?.reason ??
    gt("This message could not be confirmed on the host. Check the thread before sending again.");

  const handleResolve = (resolution: ThreadOutboxConflictResolution) => {
    if (pendingAction !== null) return;
    setPendingAction(resolution);
    const run = async () => {
      if (props.onResolve) {
        await props.onResolve(resolution);
      } else {
        await resolveOutboxMessageConflict(props.message, resolution);
      }
    };
    void run().finally(() => {
      setPendingAction(null);
    });
  };

  return (
    <View
      testID="outbox-conflict-banner"
      className="mt-2 gap-2 rounded-xl border border-warning-border bg-warning p-3"
    >
      <View className="flex-row items-center gap-2">
        <SymbolView
          name="exclamationmark.triangle"
          size={14}
          tintColorClassName="accent-warning-foreground"
        />
        <Text className="font-goat-semibold text-xs text-warning-foreground">
          {gt("Message conflict")}
        </Text>
      </View>
      <Text className="text-xs text-foreground-muted">{reason}</Text>
      <View className="flex-row items-center gap-2">
        <Pressable
          testID="outbox-conflict-retry"
          accessibilityRole="button"
          accessibilityLabel={gt("Send anyway")}
          disabled={pendingAction !== null}
          onPress={() => void handleResolve("retry")}
          className="min-h-[34px] items-center justify-center rounded-full bg-primary px-3.5 py-1.5 active:opacity-80"
        >
          <Text className="font-goat-semibold text-xs text-primary-foreground">
            {pendingAction === "retry" ? gt("Retrying...") : gt("Send anyway")}
          </Text>
        </Pressable>
        <Pressable
          testID="outbox-conflict-discard"
          accessibilityRole="button"
          accessibilityLabel={gt("Discard pending message")}
          disabled={pendingAction !== null}
          onPress={() => void handleResolve("discard")}
          className="min-h-[34px] items-center justify-center rounded-full border border-border bg-card px-3.5 py-1.5 active:opacity-80"
        >
          <Text className="font-goat-medium text-xs text-foreground">{gt("Discard")}</Text>
        </Pressable>
      </View>
    </View>
  );
}
