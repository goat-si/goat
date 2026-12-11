import { GOAT2_MEMORY_METHODS, GOAT2_SESSION_METHODS, type BotMemoryResetResult, type SessionClearedResult } from "@goat2/client/memory";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { Alert } from "react-native";

import type { Goat2MemoryClient, Goat2SessionClient } from "../connection/goat2RuntimeBridge";
import type { SafeGTFn } from "../i18n/safeGT";
import { appAtomRegistry } from "../state/atom-registry";
import { environmentSession } from "../state/session";

function formatRpcError(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = (error as { readonly message?: unknown }).message;
    if (typeof message === "string" && message.trim().length > 0) return message;
  }
  return fallback;
}

export async function clearMobileSession(input: {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly reason: "user_clear" | "bot_session_reset";
}): Promise<{ readonly ok: true; readonly result: SessionClearedResult } | { readonly ok: false; readonly message: string }> {
  const sessionOpt = appAtomRegistry.get(
    environmentSession.transportSessionValueAtom(input.environmentId),
  );
  const rpc = Option.getOrNull(sessionOpt);
  if (!rpc) {
    return { ok: false, message: "Not connected to the host." };
  }
  const client = rpc.client as unknown as Partial<Goat2SessionClient>;
  const clearFn = client[GOAT2_SESSION_METHODS.clearSession];
  if (typeof clearFn !== "function") {
    return { ok: false, message: "This host does not support clearing sessions yet." };
  }
  try {
    const result = await Effect.runPromise(
      clearFn({ threadId: input.threadId, reason: input.reason }),
    );
    return { ok: true, result };
  } catch (error) {
    return { ok: false, message: formatRpcError(error, "Could not clear the session.") };
  }
}

export async function resetMobileBotMemory(input: {
  readonly environmentId: EnvironmentId;
  readonly botId: string;
}): Promise<{ readonly ok: true; readonly result: BotMemoryResetResult } | { readonly ok: false; readonly message: string }> {
  const sessionOpt = appAtomRegistry.get(
    environmentSession.transportSessionValueAtom(input.environmentId),
  );
  const rpc = Option.getOrNull(sessionOpt);
  if (!rpc) {
    return { ok: false, message: "Not connected to the host." };
  }
  const client = rpc.client as unknown as Partial<Goat2MemoryClient>;
  const resetFn = client[GOAT2_MEMORY_METHODS.resetBotMemory];
  if (typeof resetFn !== "function") {
    return { ok: false, message: "This host does not support resetting bot memory yet." };
  }
  try {
    const result = await Effect.runPromise(resetFn({ botId: input.botId }));
    return { ok: true, result };
  } catch (error) {
    return { ok: false, message: formatRpcError(error, "Could not reset bot memory.") };
  }
}

export function confirmResetMobileBotMemory(
  gt: SafeGTFn,
  input: {
    readonly botName: string;
    readonly onConfirm: () => void;
  },
): void {
  const title = gt("Reset {name}'s memory?", { name: input.botName });
  const wiped = gt(
    "Wipes {name}'s MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.",
    { name: input.botName },
  );
  const kept = gt(
    "Keeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript.",
  );
  Alert.alert(title, `${wiped}\n\n${kept}`, [
    { text: gt("Cancel"), style: "cancel" },
    {
      text: gt("Reset bot memory"),
      style: "destructive",
      onPress: input.onConfirm,
    },
  ]);
}
