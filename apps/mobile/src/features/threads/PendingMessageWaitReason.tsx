import type { MessageId } from "@goat/contracts";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import { useQueuedMessageConflict } from "../../state/threadOutboxConflicts";
import { useQueuedMessageWaitReason } from "../../state/threadOutboxWaitReasons";
import { useWorkspaceEnvironments } from "../../state/workspace";
import {
  retryQueuedMessage,
  UPLOAD_RETRY_EXHAUSTED_REASON,
} from "../../state/threadOutboxRetryRequests";
import {
  checkUncertainQueuedMessage,
  discardUncertainQueuedMessage,
  resendUncertainQueuedMessage,
  useQueuedMessageDeliveryChecking,
  useQueuedMessageDeliveryUncertain,
} from "../../state/threadOutboxUncertain";
import { ThreadOutboxConflictBanner } from "./ThreadOutboxConflictBanner";

function PillAction(props: {
  readonly label: string;
  readonly disabled?: boolean;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityState={{ disabled: Boolean(props.disabled) }}
      disabled={props.disabled}
      className="min-h-[44px] min-w-[44px] items-center justify-center px-2 active:opacity-60"
      onPress={props.onPress}
    >
      <Text
        className={
          props.disabled
            ? "font-goat-medium text-xs text-foreground-tertiary"
            : "font-goat-medium text-xs text-foreground"
        }
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

/**
 * The server's reason a pending message is still waiting, an inline muted pill
 * when delivery outcome is uncertain (`Goat2ResultUnknownError`) offering Check / Resend / Discard,
 * or a conflict resolution banner when the outbox item entered `conflict` state.
 */
export function PendingMessageWaitReason(props: { readonly messageId: MessageId }) {
  const gt = useSafeGT();
  const conflictMessage = useQueuedMessageConflict(props.messageId);
  const uncertain = useQueuedMessageDeliveryUncertain(props.messageId);
  const checking = useQueuedMessageDeliveryChecking(props.messageId);
  const reason = useQueuedMessageWaitReason(props.messageId);
  const environments = useWorkspaceEnvironments();

  if (conflictMessage !== null) {
    return <ThreadOutboxConflictBanner message={conflictMessage} />;
  }

  if (uncertain) {
    return (
      <View className="mt-1.5 items-end">
        <View
          accessibilityRole="summary"
          className="flex-row flex-wrap items-center gap-1 rounded-full border border-border-subtle bg-subtle px-3"
        >
          <SymbolView
            name="questionmark.circle"
            size={12}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
          <Text className="text-xs text-foreground-muted">{gt("Delivery uncertain")}</Text>
          <Text
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            className="text-xs text-foreground-tertiary"
          >
            ·
          </Text>
          <PillAction
            label={checking ? gt("Checking…") : gt("Check")}
            disabled={checking}
            onPress={() => {
              void checkUncertainQueuedMessage(props.messageId);
            }}
          />
          <Text
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            className="text-xs text-foreground-tertiary"
          >
            /
          </Text>
          <PillAction
            label={gt("Resend")}
            disabled={checking}
            onPress={() => resendUncertainQueuedMessage(props.messageId)}
          />
          <Text
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            className="text-xs text-foreground-tertiary"
          >
            /
          </Text>
          <PillAction
            label={gt("Discard")}
            disabled={checking}
            onPress={() => {
              void discardUncertainQueuedMessage(props.messageId);
            }}
          />
        </View>
      </View>
    );
  }

  if (reason === undefined) return null;
  return (
    <View className="mt-1 items-end">
      <Text className="pr-0.5 text-right text-xs text-foreground-secondary">
        {typeof reason === "string"
          ? reason
          : gt("Plan mode isn't available for this engine on {Machine}. Switch to Build, then send again.", {
              Machine: environments.find((environment) => environment.environmentId === reason.environmentId)
                ?.environmentLabel ?? reason.environmentId,
            })}
      </Text>
      {reason === UPLOAD_RETRY_EXHAUSTED_REASON ? (
        <Button tone="text" label={gt("Retry")} onPress={() => retryQueuedMessage(props.messageId)} />
      ) : null}
    </View>
  );
}
