import { BOT_CHAT_UNAVAILABLE } from "@goat2/client-runtime/goatBot";
import * as Cause from "effect/Cause";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import type { StartThreadTurnInput } from "@goat2/client-runtime/operations";
import type { CommandId, EnvironmentId } from "@goat2/contracts";
import { observePenInput } from "../connection/penSocket";
import { appAtomRegistry } from "./atom-registry";
import { scopedThreadKey } from "../lib/scopedEntities";
import { mergeComposerDraftContent } from "./use-composer-drafts";
import { threadEnvironment } from "./threads";

/**
 * The standard mobile startTurn receipt carries a sequence. A caller following
 * one particular reply also needs the host input ID. Observe the matching
 * input.accepted before dispatch, including when it precedes the RPC result.
 */
export async function startThreadTurnWithReceipt(
  environmentId: EnvironmentId,
  nodeId: string,
  signal: AbortSignal,
  input: StartThreadTurnInput & { readonly commandId: CommandId },
): Promise<string> {
  if (signal.aborted) throw new Error("Turn cancelled");
  let accepted: (value: string | null) => void;
  const echo = new Promise<string | null>((resolve) => {
    accepted = resolve;
  });
  const unwatch = observePenInput(nodeId, input.threadId, input.commandId, (id) => accepted(id));
  const cancel = () => {
    clearTimeout(deadline);
    unwatch();
    accepted(null);
  };
  const deadline = setTimeout(cancel, 30_000);
  signal.addEventListener("abort", cancel, { once: true });
  try {
    const result = await runAtomCommand(appAtomRegistry, threadEnvironment.startTurn, {
      environmentId,
      input,
    });
    if (result._tag === "Failure") {
      const error = Cause.squash(result.cause);
      // A refused utterance has no outbox entry. Never replay a lost acknowledgement.
      if (!signal.aborted && error instanceof Error && error.message === BOT_CHAT_UNAVAILABLE) {
        await mergeComposerDraftContent(scopedThreadKey(environmentId, input.threadId), {
          text: input.message.text,
          attachments: [],
        });
      }
      throw new Error("Thread refused turn");
    }
    const id = await echo;
    if (!id) throw new Error("Input not confirmed");
    return id;
  } finally {
    clearTimeout(deadline);
    signal.removeEventListener("abort", cancel);
    unwatch();
  }
}
