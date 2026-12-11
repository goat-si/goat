import type { Goat2ProviderWait, ServerProviderCompatibilityAdvisory } from "@goat2/contracts";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { presentProviderWait, type ThreadActivity } from "./providerWait";

/**
 * Notices above the composer: the run's wait on its model, provider compatibility, model
 * availability, and why send is blocked.
 */
export function ComposerNotices(props: {
  readonly advisory: ServerProviderCompatibilityAdvisory | undefined;
  readonly modelUnavailable: boolean;
  readonly onOpenModelSettings: () => void;
  readonly sendBlockedReason: string | null;
  /** The thread card's wait on its model (P0 "A turn waits forever when the model never answers"). */
  readonly providerWait?: Goat2ProviderWait | undefined;
  /** What the phone sees of the thread: a silence notice it contradicts stays hidden. */
  readonly threadActivity?: ThreadActivity | undefined;
  /** Retry once the host gave up: retry_thread sends the run's messages again. */
  readonly onRetryProviderWait?: (() => void) | undefined;
}) {
  const wait = presentProviderWait(props.providerWait, undefined, props.threadActivity);
  const advisory =
    props.advisory?.message &&
    (props.advisory.status === "unsupported" || props.advisory.status === "broken")
      ? props.advisory
      : null;
  return (
    <>
      {wait ? (
        <View
          accessibilityRole="alert"
          accessibilityLiveRegion={wait.tone === "error" ? "assertive" : "polite"}
          className={wait.tone === "error" ? "bg-danger px-3 py-2" : "px-3 py-2"}
        >
          <Text
            className={
              wait.tone === "error"
                ? "font-goat-semibold text-xs text-danger-foreground"
                : "font-goat-semibold text-xs text-foreground"
            }
          >
            {wait.title}
          </Text>
          {wait.detail ? (
            <Text
              numberOfLines={3}
              className={
                wait.tone === "error"
                  ? "text-xs text-danger-foreground"
                  : "text-xs text-foreground-secondary"
              }
            >
              {wait.detail}
            </Text>
          ) : null}
          {wait.offerRecovery ? (
            <View className="flex-row gap-3 pt-1">
              {props.onRetryProviderWait ? (
                <Button label="Retry" tone="text" onPress={props.onRetryProviderWait} />
              ) : null}
              <Button label="Change model" tone="text" onPress={props.onOpenModelSettings} />
            </View>
          ) : null}
        </View>
      ) : null}
      {advisory ? (
        <Text
          accessibilityRole={advisory.status === "broken" ? "alert" : undefined}
          accessibilityLiveRegion={advisory.status === "broken" ? "assertive" : "polite"}
          className={
            advisory.status === "broken"
              ? "bg-danger px-3 py-2 text-xs text-danger-foreground"
              : "px-3 py-2 text-xs text-foreground"
          }
        >
          {advisory.message}
        </Text>
      ) : null}
      {props.modelUnavailable ? (
        <Button
          label="Model unavailable. Open model settings."
          tone="text"
          onPress={props.onOpenModelSettings}
        />
      ) : null}
      {props.sendBlockedReason !== null ? (
        <Text
          accessibilityLiveRegion="polite"
          className="px-3 pb-1.5 text-xs text-foreground-muted"
          numberOfLines={2}
        >
          {props.sendBlockedReason}
        </Text>
      ) : null}
    </>
  );
}
