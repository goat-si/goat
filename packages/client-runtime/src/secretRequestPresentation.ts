/**
 * Decides what a secret request card may say. Returns states, never sentences: each app holds the wording.
 * Nothing here may claim more than the host reported.
 */
import type {
  SecretRouteTrust,
  SecretVaultChoice,
  VaultSkipReason,
} from "./secretRequestExtras.ts";

export type SecretRouteTier =
  | "checking"
  | "local"
  | "direct_encrypted"
  | "pen_relay_sealed"
  | "hub_forwarded_sealed"
  | "hub_web_relayed"
  | "direct_unpinned_sas"
  | "not_reported"
  | "hub_unsealed"
  | "unverified";

export type SecretRouteState =
  | { readonly type: "checking" }
  /** The host does not support the check (an older host). */
  | {
      readonly type: "unsupported";
      /** Another machine will receive the value, so the connected host passes it on and can read it. */
      readonly forwarded: boolean;
      /** This machine supported the check before. Losing it looks like an attack, not an old version. */
      readonly supportedBefore: boolean;
    }
  /** The host supports the check, but it failed. */
  | { readonly type: "failed" }
  | { readonly type: "reported"; readonly trust: SecretRouteTrust };

export interface SecretRouteBadge {
  readonly tier: SecretRouteTier;
  readonly tone: "neutral" | "warning" | "danger";
  readonly inputLocked: boolean;
  /** Locked until the person reads the warning and chooses to trust the forwarding hub. */
  readonly canUnlock?: true;
}

const LOCKED: SecretRouteBadge = { tier: "unverified", tone: "danger", inputLocked: true };

export function secretRouteBadge(state: SecretRouteState): SecretRouteBadge {
  if (state.type === "checking") return { tier: "checking", tone: "neutral", inputLocked: true };
  if (state.type === "unsupported") {
    if (state.supportedBefore) return LOCKED;
    return state.forwarded
      ? { tier: "hub_unsealed", tone: "warning", inputLocked: true, canUnlock: true }
      : { tier: "not_reported", tone: "neutral", inputLocked: false };
  }
  if (state.type === "failed") return LOCKED;
  const { trust } = state;
  if (trust.penLockRequired === true && trust.penLockEnabled !== true) return LOCKED;
  switch (trust.kind) {
    case "local":
    case "direct_encrypted":
    case "hub_forwarded_sealed":
      return { tier: trust.kind, tone: "neutral", inputLocked: false };
    case "pen_relay_sealed":
      return trust.penLockEnabled === true
        ? { tier: trust.kind, tone: "neutral", inputLocked: false }
        : LOCKED;
    case "hub_web_relayed":
    case "direct_unpinned_sas":
      return { tier: trust.kind, tone: "warning", inputLocked: false };
    case "unverified":
      return LOCKED;
  }
}

const TIER_STRENGTH: Readonly<Record<SecretRouteTier, number>> = {
  local: 5,
  direct_encrypted: 4,
  pen_relay_sealed: 4,
  hub_forwarded_sealed: 3,
  not_reported: 2,
  hub_web_relayed: 1,
  hub_unsealed: 1,
  direct_unpinned_sas: 1,
  checking: 0,
  unverified: 0,
};

/** True when the person agreed to one connection and would now send over a weaker or different one. */
export function isRouteDowngrade(seen: SecretRouteState, now: SecretRouteState): boolean {
  if (TIER_STRENGTH[secretRouteBadge(now).tier] < TIER_STRENGTH[secretRouteBadge(seen).tier]) return true;
  if (seen.type !== "reported" || now.type !== "reported") return false;
  return (
    seen.trust.targetMachine !== now.trust.targetMachine ||
    (seen.trust.pqNegotiated === true && now.trust.pqNegotiated !== true)
  );
}

export type SecretAgentAccess = "hidden_from_agent" | "commands_can_read";

export function secretAgentAccess(delivery: string | undefined): SecretAgentAccess {
  return delivery === "file" ? "commands_can_read" : "hidden_from_agent";
}

export type SecretReceipt =
  | { readonly type: "delivered_for_origin"; readonly origin: string }
  | { readonly type: "delivered" }
  | { readonly type: "saved_to_vault"; readonly origin: string | null }
  | { readonly type: "vault_item_sent"; readonly itemName: string }
  | { readonly type: "file"; readonly maxHours: 1 | 24 }
  | { readonly type: "skipped" };

const ONE_HOUR_SECONDS = 3600;

/** No host confirms a completed page fill yet, so no receipt says a value was entered on a page. */
export function secretReceipt(input: {
  readonly outcome: "answered" | "declined" | "cancelled";
  readonly delivery?: string | undefined;
  readonly origin?: string | undefined;
  readonly savedToVault?: boolean | undefined;
  readonly vaultItemName?: string | undefined;
  readonly fileTtlSeconds?: number | undefined;
}): SecretReceipt {
  if (input.outcome !== "answered") return { type: "skipped" };
  if (input.delivery === "file") {
    const oneHour = input.fileTtlSeconds !== undefined && input.fileTtlSeconds <= ONE_HOUR_SECONDS;
    return { type: "file", maxHours: oneHour ? 1 : 24 };
  }
  if (input.vaultItemName) return { type: "vault_item_sent", itemName: input.vaultItemName };
  if (input.savedToVault === true) return { type: "saved_to_vault", origin: input.origin ?? null };
  return input.origin
    ? { type: "delivered_for_origin", origin: input.origin }
    : { type: "delivered" };
}

/** Saving is for one value that will still work tomorrow, never a login, a card or a one-time code. */
export function canSaveSecretToVault(kind: string | undefined): boolean {
  return kind === undefined || kind === "secret";
}

/** Mirrors IDENTITY_PROVIDER_HOSTS in crates/goat2-host-secrets/src/blocked_hosts.rs (a test compares them). */
export const IDENTITY_PROVIDER_HOSTS: ReadonlyArray<string> = [
  "accounts.google.com",
  "myaccount.google.com",
  "signin.google.com",
  "accounts.youtube.com",
  "appleid.apple.com",
  "idmsa.apple.com",
  "account.apple.com",
  "login.microsoft.com",
  "login.microsoftonline.com",
  "login.live.com",
  "account.live.com",
  "login.windows.net",
  "account.microsoft.com",
  "okta.com",
  "oktapreview.com",
  "okta-emea.com",
  "auth0.com",
  "onelogin.com",
  "duosecurity.com",
  "pingone.com",
  "pingidentity.com",
  "signin.aws.amazon.com",
  "awsapps.com",
  "github.com",
  "www.github.com",
  "gitlab.com",
  "www.gitlab.com",
  "facebook.com",
  "www.facebook.com",
  "m.facebook.com",
  "id.atlassian.com",
  "auth.atlassian.com",
  "login.salesforce.com",
  "accounts.shopify.com",
  "login.yahoo.com",
  "id.twitch.tv",
  "accounts.firefox.com",
  "auth.openai.com",
  "auth.anthropic.com",
];

/** Mirrors PAYMENT_CHECKOUT_HOSTS in the same file. */
export const PAYMENT_HOSTS: ReadonlyArray<string> = [
  "stripe.com",
  "paypal.com",
  "adyen.com",
  "squareup.com",
  "braintreegateway.com",
  "tosspayments.com",
  "kakaopay.com",
  "pay.naver.com",
  "applepay.cdn-apple.com",
  "pay.google.com",
  "pay.amazon.com",
  "checkout.shopify.com",
  "klarna.com",
  "affirm.com",
  "afterpay.com",
  "worldpay.com",
  "checkout.com",
  "razorpay.com",
  "mollie.com",
  "paddle.com",
  "authorize.net",
  "alipay.com",
  "pay.weixin.qq.com",
];

const PROTECTED_HOSTS = [...IDENTITY_PROVIDER_HOSTS, ...PAYMENT_HOSTS];
const LOOPBACK_HOSTS: ReadonlySet<string> = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** The canonical origin the card shows, or null when the text is not an http(s) address. */
export function canonicalSecretOrigin(value: string | undefined): string | null {
  if (!value) return null;
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url.origin : null;
  } catch {
    return null;
  }
}

/**
 * The page a request is for. Hosts name the field `siteOrigin` today and `origin` in the shared contract. When both are
 * there and disagree, `conflict` is true and the card must not take a value.
 */
export function secretRequestOrigin(value: unknown): { readonly origin: string | undefined; readonly conflict: boolean } {
  const source = typeof value === "object" && value !== null ? (value as Readonly<Record<string, unknown>>) : {};
  const site = typeof source.siteOrigin === "string" && source.siteOrigin !== "" ? source.siteOrigin : undefined;
  const other = typeof source.origin === "string" && source.origin !== "" ? source.origin : undefined;
  const same = (canonicalSecretOrigin(site) ?? site) === (canonicalSecretOrigin(other) ?? other);
  return { origin: site ?? other, conflict: site !== undefined && other !== undefined && !same };
}

/**
 * The one saved item the card may suggest in a single click. It still waits for that click.
 * Returns null for sign-in providers, payment pages, plain http, several accounts, or any skip reason.
 */
export function suggestedVaultChoice(input: {
  readonly origin: string | undefined;
  readonly choices: ReadonlyArray<SecretVaultChoice>;
  readonly vaultSkip: VaultSkipReason | null;
  readonly inputLocked: boolean;
}): SecretVaultChoice | null {
  const origin = canonicalSecretOrigin(input.origin);
  const only = input.choices.length === 1 ? input.choices[0] : undefined;
  if (!origin || !only || input.vaultSkip !== null || input.inputLocked) return null;
  if (canonicalSecretOrigin(only.origin) !== origin) return null;
  const url = new URL(origin);
  if (url.protocol !== "https:" && !LOOPBACK_HOSTS.has(url.hostname)) return null;
  const blocked = PROTECTED_HOSTS.some(
    (host) => url.hostname === host || url.hostname.endsWith("." + host),
  );
  return blocked ? null : only;
}
