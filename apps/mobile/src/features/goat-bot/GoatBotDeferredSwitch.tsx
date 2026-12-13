import type { EnvironmentId } from "@goat2/contracts";
import { useState } from "react";
import { Pressable, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import {
  deferredProviderSwitch,
  type BotThreadShellLike,
  type GoatBotNextModel,
} from "./deferredProviderSwitch";

/** Stops the bot's running turn (thread.turn.interrupt); the route screen owns the command. */
export type StopBotTurn = (target: {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly runId: string;
}) => Promise<unknown> | void;

/**
 * Above the bot's message box while a provider switch waits for the running turn: "Switching to <provider> next turn",
 * and Switch now for someone who may stop turns, which stops the running turn so the host applies the switch at once.
 */
export function GoatBotDeferredSwitch(props: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  /** The conversation's thread shell, as the chat's session reads it. */
  readonly shell: BotThreadShellLike | null;
  readonly next: GoatBotNextModel | null;
  readonly onStopTurn: StopBotTurn | null;
  /** Shared pending state from the chat's turn-stop controller when present. */
  readonly stopping?: boolean | undefined;
  /** Whether this person may act in the chat now (the same gate as sending to the bot). */
  readonly mayStop: boolean;
}) {
  const gt = useSafeGT();
  const { environmentId, threadId } = props;
  const [localStopping, setLocalStopping] = useState<string | null>(null);
  const pending = deferredProviderSwitch(props.shell, props.next);
  if (pending === null || environmentId === null || threadId === null) return null;
  const provider = pending.providerLabel;
  const stop = props.onStopTurn;
  const sharedStopping = props.stopping !== undefined;
  const busy = sharedStopping ? props.stopping === true : localStopping === pending.runId;
  const switchNow = () => {
    if (busy || stop === null) return;
    if (sharedStopping) {
      void stop({ environmentId, threadId, runId: pending.runId });
      return;
    }
    setLocalStopping(pending.runId);
    void Promise.resolve(stop({ environmentId, threadId, runId: pending.runId })).finally(() =>
      setLocalStopping(null),
    );
  };
  return (
    <View
      testID="goat-bot-deferred-switch"
      accessibilityLiveRegion="polite"
      className="min-h-[44px] flex-row flex-wrap items-center gap-1.5 rounded-lg border border-border bg-subtle px-2.5 py-1"
    >
      <Text numberOfLines={1} className="shrink text-xs text-foreground-muted">
        {gt("Switching to {provider} next turn", { provider })}
      </Text>
      {props.mayStop && stop !== null ? (
        <>
          <Text
            accessibilityElementsHidden
            importantForAccessibility="no"
            className="text-xs text-foreground-muted"
          >
            ·
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Stop the current turn and switch to {provider} now", {
              provider,
            })}
            accessibilityState={{ disabled: busy }}
            disabled={busy}
            onPress={switchNow}
            className="min-h-[44px] justify-center px-1 active:opacity-70"
          >
            <Text className="text-xs font-medium text-foreground">{gt("Switch now")}</Text>
          </Pressable>
        </>
      ) : null}
    </View>
  );
}
