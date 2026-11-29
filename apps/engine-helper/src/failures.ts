// Safe failure text for SDK engines. An engine's error text tells the person what to fix, but it
// can carry anything (keys, paths, prompts), so it is only classified here and never shown.
// Phrase matching is v1's (packages/provider-cursor/src/server/cloud/runError.ts:1-46): a bounded
// prefix, and phrases that stand alone, not inside a name or path. Anything unclear stays with the
// engine's general sentence.

/** What the app should tell the person, and whether a sign-in is needed. */
export type SafeFailure = { readonly message: string; readonly kind: "usage_limit" | "provider_error"; readonly auth: boolean };
export type FailureCategory = "auth" | "usage_limit" | "billing" | "model_not_found";

const ALONE = (phrases: ReadonlyArray<string>) =>
  new RegExp("(?<=^|[\\s,;:!?(])(?:" + phrases.join("|") + ")(?=$|[\\s,;:!?)]|\\.(?:\\s|$))", "i");

// v1 runError.ts ACCESS_REFUSED, plus a rejected or expired key or token.
const ACCESS_REFUSED = ALONE([
  "unauthori[sz]ed",
  "unauthenticated",
  "authenticat\\w{0,6}:? +(?:required|failed)",
  "not (?:signed|logged) in",
  "(?:sign|log)[- ]?in (?:required|again)",
  "invalid api key",
  "incorrect api key",
  "(?:api key|token|credentials?) (?:(?:has|have) )?(?:expired|been revoked)",
  "expired (?:api key|token|credentials?)",
]);
// v1 runError.ts ACCOUNT_LIMIT, split: usage limits reset, billing needs the account fixed (v1
// keeps HTTP 402 out of usage_limit: provider-opencode/src/server/v2/adapterUtilities.ts:138).
const USAGE_LIMIT = ALONE([
  "(?:usage|request|monthly|team|account|plan) quota (?:exceeded|reached)",
  "(?:account|team|plan|monthly|daily) usage limit",
  "usage limit (?:for|on) (?:your|this) (?:account|team|plan)",
  "plan limit",
  "out of (?:usage|requests)",
  "rate limit(?:ed| exceeded| reached)?",
]);
const BILLING = ALONE([
  "(?:no|insufficient|not enough|out of)(?: usage)? credits?",
  "credit balance",
  "spend(?:ing)? limit",
  "billing (?:issue|problem|required|error)",
  "payment (?:required|failed|method)",
  "upgrade (?:your|to a) plan",
]);
const MODEL_NOT_FOUND = ALONE([
  "model(?: \\S{1,120})? (?:not found|does not exist|is not available|not supported)",
  "(?:unknown|no such) model",
  "model not found",
]);
// provider-opencode/src/server/v2/adapterUtilities.ts:131-135: a spent Claude plan through OpenCode.
const CLAUDE_PLAN_LIMIT = /^You've hit your [^\n·]*\blimit\b/;

/** Classify an engine failure from its structured fields and (only for matching) its text. */
export function failureCategory(signal: { readonly status?: unknown; readonly type?: unknown; readonly name?: unknown; readonly code?: unknown; readonly text?: unknown }): FailureCategory | undefined {
  const status = typeof signal.status === "number" ? signal.status : undefined;
  const type = typeof signal.type === "string" ? signal.type : "";
  const name = typeof signal.name === "string" ? signal.name : "";
  const text = typeof signal.text === "string" ? signal.text.slice(0, 2000) : "";
  // v1 provider-opencode/src/server/textGeneration.ts:108-117 (auth 401/403, limit 429).
  if (status === 401 || status === 403 || name === "ProviderAuthError" || name === "AuthenticationError" || type === "provider.auth" || ACCESS_REFUSED.test(text)) return "auth";
  if (status === 402 || BILLING.test(text)) return "billing";
  if (status === 429 || name === "RateLimitError" || type === "provider.quota" || type === "provider.rate-limit" || CLAUDE_PLAN_LIMIT.test(text) || USAGE_LIMIT.test(text)) return "usage_limit";
  if (MODEL_NOT_FOUND.test(text)) return "model_not_found";
  return undefined;
}

/** The fixed sentence for a category; `engine` is the product name ("OpenCode", "Muse", "Cursor"). */
export function safeFailure(engine: string, category: FailureCategory): SafeFailure {
  switch (category) {
    case "auth": return { message: `${engine} sign-in required: the provider rejected the credentials.`, kind: "provider_error", auth: true };
    case "usage_limit": return { message: `${engine} usage limit reached.`, kind: "usage_limit", auth: false };
    case "billing": return { message: `${engine} stopped: the provider account needs billing or credits.`, kind: "provider_error", auth: false };
    case "model_not_found": return { message: `${engine} stopped: the selected model was not found.`, kind: "provider_error", auth: false };
  }
}
