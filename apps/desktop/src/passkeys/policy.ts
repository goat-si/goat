import { isIP } from "node:net";
import { PasskeyBridgeError } from "./types.ts";

export type BlockedHostCategory = "identity_provider" | "payment_checkout";

export interface BlockedHostRule {
  readonly host: string;
  readonly includeSubdomains: boolean;
  readonly category: BlockedHostCategory;
}

function idpRule(host: string, includeSubdomains: boolean): BlockedHostRule {
  return { host, includeSubdomains, category: "identity_provider" };
}

function paymentRule(host: string): BlockedHostRule {
  return { host, includeSubdomains: true, category: "payment_checkout" };
}

/**
 * Immutable identity-provider sign-in host rules mirrored from
 * `crates/goat2-host/src/secrets/blocked_hosts.rs`.
 *
 * For passkey ceremonies (credential actions), all listed hosts are unconditionally blocked.
 */
export const IDENTITY_PROVIDER_HOSTS: readonly BlockedHostRule[] = [
  // Google
  idpRule("accounts.google.com", true),
  idpRule("myaccount.google.com", true),
  idpRule("signin.google.com", true),
  idpRule("accounts.youtube.com", true),
  // Apple
  idpRule("appleid.apple.com", true),
  idpRule("idmsa.apple.com", true),
  idpRule("account.apple.com", true),
  // Microsoft
  idpRule("login.microsoft.com", true),
  idpRule("login.microsoftonline.com", true),
  idpRule("login.live.com", true),
  idpRule("account.live.com", true),
  idpRule("login.windows.net", true),
  idpRule("account.microsoft.com", true),
  // Okta
  idpRule("okta.com", true),
  idpRule("oktapreview.com", true),
  idpRule("okta-emea.com", true),
  // Auth0
  idpRule("auth0.com", true),
  // OneLogin / Duo / Ping
  idpRule("onelogin.com", true),
  idpRule("duosecurity.com", true),
  idpRule("pingone.com", true),
  idpRule("pingidentity.com", true),
  // AWS
  idpRule("signin.aws.amazon.com", true),
  idpRule("awsapps.com", true),
  // GitHub / GitLab / Facebook (unconditional for credential actions)
  idpRule("github.com", false),
  idpRule("www.github.com", false),
  idpRule("gitlab.com", false),
  idpRule("www.gitlab.com", false),
  idpRule("facebook.com", false),
  idpRule("www.facebook.com", false),
  idpRule("m.facebook.com", false),
  // Atlassian / Salesforce / dedicated auth endpoints
  idpRule("id.atlassian.com", true),
  idpRule("auth.atlassian.com", true),
  idpRule("login.salesforce.com", true),
  idpRule("accounts.shopify.com", true),
  idpRule("login.yahoo.com", true),
  idpRule("id.twitch.tv", true),
  idpRule("accounts.firefox.com", true),
  idpRule("auth.openai.com", true),
  idpRule("auth.anthropic.com", true),
];

/**
 * Immutable list of 23 payment and checkout host rules mirrored from
 * `crates/goat2-host/src/secrets/blocked_hosts.rs`.
 */
export const PAYMENT_CHECKOUT_HOSTS: readonly BlockedHostRule[] = [
  paymentRule("stripe.com"),
  paymentRule("paypal.com"),
  paymentRule("adyen.com"),
  paymentRule("squareup.com"),
  paymentRule("braintreegateway.com"),
  paymentRule("tosspayments.com"),
  paymentRule("kakaopay.com"),
  paymentRule("pay.naver.com"),
  paymentRule("applepay.cdn-apple.com"),
  paymentRule("pay.google.com"),
  paymentRule("pay.amazon.com"),
  paymentRule("checkout.shopify.com"),
  paymentRule("klarna.com"),
  paymentRule("affirm.com"),
  paymentRule("afterpay.com"),
  paymentRule("worldpay.com"),
  paymentRule("checkout.com"),
  paymentRule("razorpay.com"),
  paymentRule("mollie.com"),
  paymentRule("paddle.com"),
  paymentRule("authorize.net"),
  paymentRule("alipay.com"),
  paymentRule("pay.weixin.qq.com"),
];

const ALL_BLOCKED_RULES: readonly BlockedHostRule[] = [
  ...PAYMENT_CHECKOUT_HOSTS,
  ...IDENTITY_PROVIDER_HOSTS,
];

/**
 * Multi-label public suffixes and shared hosting platforms that must never be accepted as a
 * WebAuthn Relying Party Identifier (`rpId`). Single-label TLDs are rejected separately by the
 * two-label minimum check.
 */
const PUBLIC_SUFFIXES: ReadonlySet<string> = new Set([
  // UK
  "co.uk",
  "org.uk",
  "ac.uk",
  "gov.uk",
  "me.uk",
  "net.uk",
  "sch.uk",
  "ltd.uk",
  "plc.uk",
  // Australia
  "com.au",
  "net.au",
  "org.au",
  "edu.au",
  "gov.au",
  "asn.au",
  "id.au",
  // Japan
  "co.jp",
  "ne.jp",
  "or.jp",
  "go.jp",
  "ac.jp",
  "ed.jp",
  "gr.jp",
  "lg.jp",
  "ad.jp",
  // Korea
  "co.kr",
  "or.kr",
  "go.kr",
  "ne.kr",
  "re.kr",
  "pe.kr",
  "ac.kr",
  "es.kr",
  "ms.kr",
  "hs.kr",
  "sc.kr",
  "kg.kr",
  "seoul.kr",
  // Brazil
  "com.br",
  "net.br",
  "org.br",
  "gov.br",
  "edu.br",
  // China / Taiwan / Singapore / Hong Kong
  "com.cn",
  "net.cn",
  "org.cn",
  "gov.cn",
  "edu.cn",
  "ac.cn",
  "com.tw",
  "net.tw",
  "org.tw",
  "gov.tw",
  "edu.tw",
  "idv.tw",
  "com.sg",
  "net.sg",
  "org.sg",
  "gov.sg",
  "edu.sg",
  "com.hk",
  "net.hk",
  "org.hk",
  "gov.hk",
  "edu.hk",
  "idv.hk",
  // New Zealand / South Africa / India / Israel / Indonesia
  "co.nz",
  "net.nz",
  "org.nz",
  "govt.nz",
  "ac.nz",
  "geek.nz",
  "gen.nz",
  "co.za",
  "org.za",
  "gov.za",
  "ac.za",
  "net.za",
  "co.in",
  "net.in",
  "org.in",
  "gov.in",
  "ac.in",
  "edu.in",
  "res.in",
  "nic.in",
  "co.il",
  "org.il",
  "ac.il",
  "gov.il",
  "co.id",
  "or.id",
  "ac.id",
  "go.id",
  "web.id",
  // Other common ccTLD second-level registries
  "com.mx",
  "org.mx",
  "gob.mx",
  "edu.mx",
  "com.tr",
  "net.tr",
  "org.tr",
  "gov.tr",
  "edu.tr",
  "com.ar",
  "net.ar",
  "org.ar",
  "gov.ar",
  "edu.ar",
  "com.my",
  "net.my",
  "org.my",
  "gov.my",
  "edu.my",
  "com.ph",
  "net.ph",
  "org.ph",
  "gov.ph",
  "edu.ph",
  "com.vn",
  "net.vn",
  "org.vn",
  "gov.vn",
  "edu.vn",
  "com.ua",
  "net.ua",
  "org.ua",
  "gov.ua",
  "edu.ua",
  "com.pl",
  "net.pl",
  "org.pl",
  "gov.pl",
  "edu.pl",
  "co.th",
  "or.th",
  "go.th",
  "ac.th",
  "in.th",
  // Public shared hosting / cloud suffixes
  "github.io",
  "gitlab.io",
  "vercel.app",
  "netlify.app",
  "pages.dev",
  "workers.dev",
  "appspot.com",
  "web.app",
  "firebaseapp.com",
  "herokuapp.com",
  "fly.dev",
  "onrender.com",
  "railway.app",
  "amazonaws.com",
  "s3.amazonaws.com",
  "cloudfront.net",
  "azurewebsites.net",
  "cloudapp.net",
  "googleapis.com",
  "blogspot.com",
  "wordpress.com",
  "tumblr.com",
  "ngrok.io",
  "ngrok-free.app",
  "trycloudflare.com",
]);

const LOWERCASE_HOSTNAME_PATTERN = /^[a-z0-9.-]+$/;
const ASCII_ALPHA_PATTERN = /[a-z]/;

function isSameOrSubdomain(candidate: string, ancestor: string): boolean {
  return candidate === ancestor || candidate.endsWith(`.${ancestor}`);
}

function hostMatchesRule(host: string, rule: BlockedHostRule): boolean {
  if (host === rule.host) return true;
  if (!rule.includeSubdomains) return false;
  return host.endsWith(`.${rule.host}`);
}

/**
 * Checks whether a canonical lowercase hostname is blocked as a passkey origin or RP ID.
 * Mirrors Rust `evaluate_url(..., PasskeyAssertion)` and `evaluate_passkey_rp_id` including
 * exact, subdomain, and parent-domain matches (e.g. `google.com` is blocked because
 * `accounts.google.com` is a subdomain of `google.com`).
 */
export function findBlockedPasskeyRule(host: string, checkParentDomain: boolean): BlockedHostRule | null {
  for (const rule of ALL_BLOCKED_RULES) {
    if (hostMatchesRule(host, rule)) {
      return rule;
    }
  }
  if (checkParentDomain) {
    for (const rule of ALL_BLOCKED_RULES) {
      if (isSameOrSubdomain(rule.host, host)) {
        return rule;
      }
    }
  }
  return null;
}

export function isPublicSuffix(rpId: string): boolean {
  return PUBLIC_SUFFIXES.has(rpId);
}

/**
 * Strictly validates a WebAuthn Relying Party Identifier (`rpId`).
 * Throws `PasskeyBridgeError("invalid_request", ...)` on any syntax or public-suffix violation.
 */
export function validatePasskeyRpId(rpId: unknown): string {
  if (typeof rpId !== "string" || rpId.length === 0 || Buffer.byteLength(rpId, "utf8") > 253) {
    throw new PasskeyBridgeError("invalid_request", "Invalid rpId");
  }
  if (rpId.startsWith(".") || rpId.endsWith(".")) {
    throw new PasskeyBridgeError("invalid_request", "rpId must not start or end with a dot");
  }
  if (!LOWERCASE_HOSTNAME_PATTERN.test(rpId)) {
    throw new PasskeyBridgeError("invalid_request", "rpId must be a lowercase ASCII hostname");
  }
  if (isIP(rpId) !== 0) {
    throw new PasskeyBridgeError("invalid_request", "rpId must not be an IP address");
  }

  const labels = rpId.split(".");
  if (labels.length < 2) {
    throw new PasskeyBridgeError("invalid_request", "rpId must include at least two labels");
  }
  for (const label of labels) {
    if (label.length === 0 || label.length > 63 || label.startsWith("-") || label.endsWith("-")) {
      throw new PasskeyBridgeError("invalid_request", "rpId contains an invalid DNS label");
    }
  }
  const tld = labels[labels.length - 1];
  if (tld === undefined || !ASCII_ALPHA_PATTERN.test(tld)) {
    throw new PasskeyBridgeError("invalid_request", "rpId must include a valid top-level domain");
  }
  if (isPublicSuffix(rpId)) {
    throw new PasskeyBridgeError("invalid_request", "rpId must not be a public suffix");
  }
  return rpId;
}

/**
 * Strictly validates a WebAuthn origin URL, enforces `origin` / `rpId` domain scoping, and
 * enforces the immutable IdP and payment-checkout host blocklist on both `origin` and `rpId`.
 */
export function validatePasskeyOriginAndPolicy(origin: unknown, rpId: string): string {
  if (typeof origin !== "string" || origin.length === 0 || origin.trim() !== origin) {
    throw new PasskeyBridgeError("invalid_request", "Invalid origin");
  }
  if (origin.includes("?") || origin.includes("#") || origin.includes("\\")) {
    throw new PasskeyBridgeError(
      "invalid_request",
      "Origin must contain only scheme, host, and optional port",
    );
  }

  let parsed: URL;
  try {
    parsed = new URL(origin);
  } catch {
    throw new PasskeyBridgeError("invalid_request", "Origin must be a valid https URL");
  }

  if (parsed.protocol !== "https:") {
    throw new PasskeyBridgeError("invalid_request", "Origin must use the https scheme");
  }
  if (
    parsed.username.length > 0 ||
    parsed.password.length > 0 ||
    parsed.search.length > 0 ||
    parsed.hash.length > 0 ||
    (parsed.pathname !== "/" && parsed.pathname !== "")
  ) {
    throw new PasskeyBridgeError(
      "invalid_request",
      "Origin must contain only scheme, host, and optional port",
    );
  }

  // Reject non-canonical path segments that normalize to "/" (e.g. "https://example.com/a/..").
  const rawAfterScheme = origin.slice("https://".length);
  const firstSlash = rawAfterScheme.indexOf("/");
  if (firstSlash !== -1 && firstSlash !== rawAfterScheme.length - 1) {
    throw new PasskeyBridgeError(
      "invalid_request",
      "Origin must contain only scheme, host, and optional port",
    );
  }

  const originHost = parsed.hostname.toLowerCase();
  if (
    originHost.length === 0 ||
    originHost.endsWith(".") ||
    originHost.startsWith("[") ||
    isIP(originHost) !== 0
  ) {
    throw new PasskeyBridgeError(
      "invalid_request",
      "Origin host must be a canonical domain without trailing dots or IP literals",
    );
  }

  if (!isSameOrSubdomain(originHost, rpId)) {
    throw new PasskeyBridgeError(
      "origin_rp_id_mismatch",
      "Passkey origin does not match the relying party identifier",
    );
  }

  if (findBlockedPasskeyRule(originHost, false) !== null || findBlockedPasskeyRule(rpId, true) !== null) {
    throw new PasskeyBridgeError("blocked_origin", "Passkey origin is blocked for automation");
  }

  return origin;
}
