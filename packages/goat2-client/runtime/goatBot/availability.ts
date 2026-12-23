import { type ChannelListBotsInput, type EnvironmentId, type ThreadId } from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client/remote-thread-identity";
import { type GoatBotHomeTarget } from "./home.ts";

export const BOT_CHAT_UNAVAILABLE =
  "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.";

type OverrideOwnerReading = ChannelListBotsInput["expectedPoolOwner"] | null;

// Refused replies keep their request ID across reconnects and dock remounts.
// Keep only the first reading, never the held text, a session or a route callback.
const overrideOwners = new Map<string, OverrideOwnerReading>();

export const replyOverrideClientRequestId = (runId: string) => "bot-model-override:" + runId;

// A relayed thread and a direct Hub pairing can reach the very same refusal.
// The dock's clientRequestId is stable even when the request.opened line is paged out.
export function replyOverrideKey(threadId: string, clientRequestId: string): string {
  return JSON.stringify([decodeRemoteMachineThreadId(threadId)?.threadId ?? threadId, clientRequestId]);
}

export function retireReplyOverrideOwner(threadId: string, clientRequestId: string): void {
  overrideOwners.delete(replyOverrideKey(threadId, clientRequestId));
}

export function pinReplyOverrideOwner(
  threadId: string,
  clientRequestId: string,
  read: () => OverrideOwnerReading,
): OverrideOwnerReading {
  const key = replyOverrideKey(threadId, clientRequestId);
  // undefined (standalone) and null (unavailable) are both captured readings.
  if (!overrideOwners.has(key)) overrideOwners.set(key, read());
  return overrideOwners.get(key);
}

/** One machine as GOAT Bot sees it. */
export interface GoatBotEnvironmentInput {
  readonly environmentId: EnvironmentId;
  readonly connected: boolean;
  /** Transport is actively connecting or reconnecting (not settled offline/error). */
  readonly connecting?: boolean;
  readonly supportsChannelLedger: boolean;
  /** Answers `channel.getBotStatus`; older servers are paged with `listTasks`. */
  readonly supportsBotStatus?: boolean;
  readonly primary: boolean;
  readonly label?: string;
  readonly homeTarget?: GoatBotHomeTarget;
  readonly settingsSnapshot?: object | null;
  /**
   * Listed, and refused this device: its connection was blocked for authentication or permission,
   * or this client's own check said its session is gone. Absent: not known to be refused. Only an
   * offline result reads it.
   */
  readonly refused?: boolean;
  /** Refused because this browser's own server ended its cookie session; reloading leads back in. */
  readonly sessionEnded?: boolean;
}

export interface GoatBotRef {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}

/** Where asking the server for its bot stands on the current connection. */
export type GoatBotEnsureState =
  | { readonly state: "idle" }
  | { readonly state: "pending" }
  | { readonly state: "confirmed"; readonly bot: GoatBotRef }
  | { readonly state: "legacy_active" }
  | { readonly state: "failed"; readonly message?: string };

/** The one sentence Connections, the Status card, Profile and the chat use for a refusal. */
export const goatBotRefusedText = (label: string) => `GOAT on ${label} did not accept this device`;
