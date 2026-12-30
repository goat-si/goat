import { isIP } from "node:net";
import { sensitiveSurfaces } from "@goat2/secret-redaction";
import { isVendoredPublicSuffix } from "./publicSuffixList.generated.ts";
import { PasskeyBridgeError } from "./types.ts";

export type BlockedHostCategory = "identity_provider" | "payment_checkout";

export interface BlockedHostRule {
  readonly host: string;
  readonly includeSubdomains: boolean;
  readonly category: BlockedHostCategory;
}

const exactHosts: ReadonlySet<string> = new Set(sensitiveSurfaces.credentialOnlyHosts);

// Passkeys always block the listed hosts, the ones that stay open for browsing included.
export const IDENTITY_PROVIDER_HOSTS: readonly BlockedHostRule[] = sensitiveSurfaces.identityHosts.map((host) => ({
  host,
  includeSubdomains: !exactHosts.has(host),
  category: "identity_provider",
}));

export const PAYMENT_CHECKOUT_HOSTS: readonly BlockedHostRule[] = sensitiveSurfaces.paymentHosts.map((host) => ({
  host,
  includeSubdomains: true,
  category: "payment_checkout",
}));

const ALL_BLOCKED_RULES: readonly BlockedHostRule[] = [
  ...PAYMENT_CHECKOUT_HOSTS,
  ...IDENTITY_PROVIDER_HOSTS,
];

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

// An RP ID covers its subdomains, so blocking accounts.google.com also rules out google.com as an RP ID.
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
  return isVendoredPublicSuffix(rpId);
}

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

  if (rpId === "localhost") return rpId;
  if (rpId.endsWith(".localhost")) throw new PasskeyBridgeError("invalid_request", "Invalid localhost subdomain");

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

  if (!origin.startsWith("https://") && !origin.startsWith("http://")) {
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
  const rawAfterScheme = origin.slice(origin.indexOf("://") + 3);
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
    originHost.endsWith(".localhost") ||
    (parsed.protocol === "http:" && originHost !== "localhost") ||
    parsed.port === "0" ||
    originHost.startsWith("[") ||
    isIP(originHost) !== 0
  ) {
    throw new PasskeyBridgeError(
      "invalid_request",
      "Origin host must be a canonical domain without trailing dots or IP literals",
    );
  }

  if (rpId === "localhost" ? originHost !== rpId : !isSameOrSubdomain(originHost, rpId)) {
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
