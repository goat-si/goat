import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { generalWorkCopy } from "@goat2/client-runtime/goat2/general-work-timeline";
import { useState } from "react";
import { Pressable, Text } from "react-native";
import { useFormattingLocale } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";

/** GOAT 2 tasks are threads. Their owning host has no channel task-view mutation. */
export function MobileGeneralThreadActions({ thread }: { thread: EnvironmentThreadShell }) {
  const copy = generalWorkCopy(useFormattingLocale());
  const { environmentId, id: threadId } = thread;
  const capabilities = useEnvironments().presentationById.get(environmentId)?.serverConfig?.environment.capabilities;
  const pin = useAtomCommand(threadEnvironment.pin);
  const unpin = useAtomCommand(threadEnvironment.unpin);
  const settle = useAtomCommand(threadEnvironment.settle);
  const reopen = useAtomCommand(threadEnvironment.unsettle);
  const [pending, setPending] = useState(false);
  const done = thread.settledOverride === "settled";
  const request = { environmentId, input: { threadId } };
  function change(action: "pin" | "done") {
    setPending(true);
    const result = action === "pin" ? (thread.pinnedAt ? unpin(request) : pin(request))
      : done ? reopen({ environmentId, input: { threadId, reason: "user" } }) : settle(request);
    void result.finally(() => setPending(false));
  }
  return <>
    {capabilities?.threadPinning && <Pressable accessibilityRole="button" className="min-h-12 justify-center"
      disabled={pending} onPress={() => change("pin")}>
      <Text className="text-foreground">{thread.pinnedAt ? copy.unpin : copy.pin}</Text>
    </Pressable>}
    {capabilities?.threadSettlement && <Pressable accessibilityRole="button" className="min-h-12 justify-center"
      disabled={pending} onPress={() => change("done")}>
      <Text className="text-foreground">{done ? copy.reopen : copy.done}</Text>
    </Pressable>}
  </>;
}
