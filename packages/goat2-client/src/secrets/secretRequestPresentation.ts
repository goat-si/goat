/**
 * Decides what a secret request card may say. Returns states, never sentences: each app holds the wording.
 * Nothing here may claim more than the host reported.
 */
import type {
  SecretRouteTrust,
  SecretVaultChoice,
  VaultSkipReason,
} from "./secretRequestExtras.ts";

// This package has no DOM types. Every client that runs it has a URL class.
declare const URL: new (input: string) => {
  readonly protocol: string;
  readonly origin: string;
  readonly hostname: string;
};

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
  /** The host supports the check, but it failed. With `originConflict` its reply names another site than the request. */
  | { readonly type: "failed"; readonly originConflict?: true }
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

/** What the page knows about its own connection, without asking the host. */
export interface SecretViewerConnection {
  /** Another machine receives the value, so the connected host passes it on. */
  readonly forwarded: boolean;
  /** The connected host runs on the device that shows this page. */
  readonly hostOnThisDevice: boolean;
}

/**
 * A host reports the route, so a host in the middle could describe a better one. A claim that cannot be true for this
 * connection reads as `unverified`. This client never seals a value itself, so a value it passes to a hub is readable
 * there whatever the hub says.
 */
export function believableRouteTrust(trust: SecretRouteTrust, viewer: SecretViewerConnection): SecretRouteTrust {
  const { forwarded, hostOnThisDevice } = viewer;
  const impossible =
    (trust.kind === "local" && (forwarded || !hostOnThisDevice)) ||
    // This device's own host may connect on to the target. A hub elsewhere can read what it passes on.
    ((trust.kind === "direct_encrypted" || trust.kind === "pen_relay_sealed" || trust.kind === "direct_unpinned_sas") &&
      forwarded &&
      !hostOnThisDevice) ||
    trust.kind === "hub_forwarded_sealed";
  return impossible ? { ...trust, kind: "unverified" } : trust;
}

/**
 * True when the value would travel in another way than the one the person looked at: another kind of route, target or
 * hub, or a protection that is gone. They are asked again, also when the new route may be better.
 */
export function routeNeedsReview(seen: SecretRouteState, now: SecretRouteState): boolean {
  if (secretRouteBadge(now).tier !== secretRouteBadge(seen).tier) return true;
  if (seen.type !== "reported" || now.type !== "reported") return false;
  return (
    seen.trust.targetMachine !== now.trust.targetMachine ||
    seen.trust.hubName !== now.trust.hubName ||
    (seen.trust.pqNegotiated === true && now.trust.pqNegotiated !== true) ||
    (seen.trust.penLockEnabled === true && now.trust.penLockEnabled !== true)
  );
}

/** Control characters, and marks that change the direction or hide text. */
function isHiddenCode(code: number): boolean {
  return (
    code < 32 ||
    (code >= 127 && code <= 159) ||
    code === 0x061c ||
    (code >= 0x200b && code <= 0x200f) ||
    (code >= 0x2028 && code <= 0x202e) ||
    (code >= 0x2060 && code <= 0x2069) ||
    code === 0xfeff
  );
}

/** Text the agent wrote, as one short line without characters that could disguise it. */
export function agentTextLine(text: string, maxLength = 120): string {
  const chars = Array.from(text, (char) => (isHiddenCode(char.codePointAt(0) ?? 0) ? " " : char));
  const line = chars.join("").split(" ").filter((word) => word !== "").join(" ");
  const shown = Array.from(line);
  return shown.length > maxLength ? shown.slice(0, maxLength - 1).join("") + "…" : line;
}

export type SecretAgentAccess = "hidden_from_agent" | "commands_can_read";

export function secretAgentAccess(delivery: string | undefined): SecretAgentAccess {
  return delivery === "file" ? "commands_can_read" : "hidden_from_agent";
}

export type SecretReceipt =
  /** `confirmedRoute` is false when nothing vouches for the way the value travelled. */
  | { readonly type: "delivered_for_origin"; readonly origin: string; readonly confirmedRoute: boolean }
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
  readonly confirmedRoute?: boolean | undefined;
}): SecretReceipt {
  if (input.outcome !== "answered") return { type: "skipped" };
  if (input.delivery === "file") {
    const oneHour = input.fileTtlSeconds !== undefined && input.fileTtlSeconds <= ONE_HOUR_SECONDS;
    return { type: "file", maxHours: oneHour ? 1 : 24 };
  }
  if (input.vaultItemName) return { type: "vault_item_sent", itemName: input.vaultItemName };
  if (input.savedToVault === true) return { type: "saved_to_vault", origin: input.origin ?? null };
  return input.origin
    ? { type: "delivered_for_origin", origin: input.origin, confirmedRoute: input.confirmedRoute === true }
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
 * True when a sealed offer is for another site than the request. The site is in `offer.meta.canonicalOrigin`. A client
 * that cannot seal gets no offer, and then there is nothing to compare.
 */
export function offerNamesOtherSite(offer: unknown, siteOrigin: string | undefined): boolean {
  if (offer === undefined || offer === null) return false;
  const meta: unknown = typeof offer === "object" ? (offer as { readonly meta?: unknown }).meta : undefined;
  const named: unknown =
    typeof meta === "object" && meta !== null ? (meta as { readonly canonicalOrigin?: unknown }).canonicalOrigin : undefined;
  const site = typeof named === "string" && named !== "" ? named : undefined;
  const wanted = siteOrigin || undefined;
  return (canonicalSecretOrigin(site) ?? site) !== (canonicalSecretOrigin(wanted) ?? wanted);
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
