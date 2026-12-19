/** Shared external bot HTTP API method names and the read-only operations a paired phone may run. */
import type { BotApiOp, BotApiResult } from "@goat2/contracts-rs";

export type { BotApiAttemptView, BotApiKeyStatus, BotApiOp, BotApiResult } from "@goat2/contracts-rs";

export const GOAT2_BOT_API_METHODS = {
  op: "goat2.botApi.op",
} as const;

export type Goat2BotApiOpResult =
  | { readonly ok: true; readonly result: BotApiResult }
  | { readonly ok: false; readonly message: string; readonly reason: string };

export type MobileBotApiPhoneOp = Extract<BotApiOp, { readonly op: "status" | "list_attempts" }>;

export function isMobileBotApiPhoneOp(op: BotApiOp): op is MobileBotApiPhoneOp {
  return op.op === "status" || op.op === "list_attempts";
}

const BOT_API_KEY_RE = /\bgbak_[A-Za-z0-9_-]+\b/g;

/** Keeps a plaintext key out of an error surface even if a transport or test double includes one. */
export function redactBotApiSecrets(raw: string): string {
  return raw.replace(BOT_API_KEY_RE, "[redacted]");
}
