import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import type { BotThreadShellLike } from "./deferredProviderSwitch";

export type SendQueuedBotMessage = (target: {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
}) => Promise<unknown> | void;
export const QUEUED_SEND_NOW_GRACE_MS = 1500;

type Props = {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly shell: BotThreadShellLike | null;
  readonly onSendNow: SendQueuedBotMessage | null;
  readonly maySend: boolean;
};

export function GoatBotQueuedSendNow(props: Props) {
  return <QueuedSendNow key={JSON.stringify([props.environmentId, props.threadId])} {...props} />;
}

function QueuedSendNow(props: Props) {
  const gt = useSafeGT();
  const waiting = props.shell?.runtime?.status === "queued" && !props.shell.runtime.activeRunId;
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const busyRef = useRef(false);
  // oxlint-disable-next-line goat/react-effect-budget -- A continuous queued state must outlast the grace period.
  useEffect(() => {
    setReady(false);
    setFailed(false);
    if (!waiting || props.environmentId === null || props.threadId === null) return;
    const timer = setTimeout(() => setReady(true), QUEUED_SEND_NOW_GRACE_MS);
    return () => clearTimeout(timer);
  }, [waiting, props.environmentId, props.threadId]);
  if (!waiting || !ready || props.environmentId === null || props.threadId === null) return null;
  const send = async () => {
    if (
      busyRef.current ||
      props.onSendNow === null ||
      props.environmentId === null ||
      props.threadId === null
    )
      return;
    busyRef.current = true;
    setBusy(true);
    setFailed(false);
    let result: unknown;
    try {
      result = await props.onSendNow({
        environmentId: props.environmentId,
        threadId: props.threadId,
      });
    } catch {
      result = { _tag: "Failure" };
    }
    if (
      typeof result === "object" &&
      result !== null &&
      "_tag" in result &&
      result._tag === "Failure"
    )
      setFailed(true);
    busyRef.current = false;
    setBusy(false);
  };
  return (
    <View
      testID="goat-bot-queued-send-now"
      accessibilityLiveRegion="polite"
      className="min-h-12 flex-row flex-wrap items-center gap-1.5 rounded-lg border border-border bg-subtle px-2.5 py-1"
    >
      <Text numberOfLines={1} className="shrink text-xs text-foreground-muted">
        {failed ? gt("Could not send the queued message") : gt("Waiting in the queue")}
      </Text>
      {props.maySend && props.onSendNow !== null ? (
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
            accessibilityLabel={gt("Send now. The queue resumes from the first message")}
            accessibilityState={{ disabled: busy, busy }}
            disabled={busy}
            onPress={() => void send()}
            className="min-h-12 min-w-12 justify-center px-1 active:opacity-70"
          >
            <Text className="text-xs font-medium text-foreground">{gt("Send now")}</Text>
          </Pressable>
        </>
      ) : null}
    </View>
  );
}
