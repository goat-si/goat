import { DESKTOP_OAUTH_CALLBACK_SCHEMES, type OAuthCallbackScheme } from "./deepLinks.ts";

const STANDARD_NON_CUSTOM_PROTOCOLS = new Set(["http:", "https:", "file:", "about:", "data:"]);

export type AuthCallbackGateDecision =
  | { readonly allowed: true; readonly scheme: OAuthCallbackScheme }
  | {
      readonly allowed: false;
      readonly reason:
        | "missing_user_activation"
        | "not_main_frame"
        | "origin_mismatch"
        | "invalid_callback_url"
        | "scheme_mismatch";
    };

/** Returns the running channel's own custom scheme (`goat2`, `goat2-nightly`, `goat2-preview`, or `goat2-dev` for local http(s) dev). */
export function ownCustomSchemeOf(applicationUrl: string): OAuthCallbackScheme | null {
  try {
    const parsed = new URL(applicationUrl);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") return "goat2-dev";
    if (STANDARD_NON_CUSTOM_PROTOCOLS.has(parsed.protocol)) return null;
    const scheme = parsed.protocol.slice(0, -1).toLowerCase();
    return (DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme)
      ? (scheme as OAuthCallbackScheme)
      : null;
  } catch {
    return null;
  }
}

/**
 * Exact origin check supporting both standard `http:`/`https:` origins and custom desktop app schemes
 * (`goat2://app/` where `URL.origin` serializes as `"null"`).
 */
export function isExactAppOrigin(candidateUrl: string | undefined, applicationUrl: string): boolean {
  if (typeof candidateUrl !== "string" || candidateUrl.length === 0) return false;
  try {
    const app = new URL(applicationUrl);
    const candidate = new URL(candidateUrl);
    if (app.host === "" || candidate.host === "") return false;
    if (candidate.protocol !== app.protocol || candidate.host !== app.host) return false;
    if (app.protocol === "http:" || app.protocol === "https:") {
      return candidate.origin === app.origin;
    }
    return true;
  } catch {
    return false;
  }
}

export interface AuthCallbackGateInput {
  readonly callbackUrl: string;
  readonly applicationUrl: string;
  readonly senderFrameUrl: string | undefined;
  readonly isMainFrame: boolean;
  readonly hasUserActivation: boolean;
}

export function evaluateAuthCallbackGate(input: AuthCallbackGateInput): AuthCallbackGateDecision {
  if (!input.hasUserActivation) return { allowed: false, reason: "missing_user_activation" };
  if (!input.isMainFrame) return { allowed: false, reason: "not_main_frame" };
  if (!isExactAppOrigin(input.senderFrameUrl, input.applicationUrl)) return { allowed: false, reason: "origin_mismatch" };
  let parsed: URL;
  try { parsed = new URL(input.callbackUrl); } catch { return { allowed: false, reason: "invalid_callback_url" }; }
  const scheme = parsed.protocol.slice(0, -1).toLowerCase();
  if (!(DESKTOP_OAUTH_CALLBACK_SCHEMES as readonly string[]).includes(scheme)) return { allowed: false, reason: "scheme_mismatch" };
  const ownScheme = ownCustomSchemeOf(input.applicationUrl);
  if (ownScheme !== null && scheme !== ownScheme) return { allowed: false, reason: "scheme_mismatch" };
  return { allowed: true, scheme: scheme as OAuthCallbackScheme };
}

export function createAuthFlowActivationTracker(options?: { readonly now?: () => number; readonly ttlMs?: number }) {
  const now = options?.now ?? Date.now;
  const ttlMs = options?.ttlMs ?? 15 * 60_000;
  let expiresAt = 0;
  return {
    markActivated(): void { expiresAt = now() + ttlMs; },
    isActivated(): boolean { return now() <= expiresAt; },
    consumeIfActive(): boolean { if (now() > expiresAt) return false; expiresAt = 0; return true; },
    clear(): void { expiresAt = 0; },
  };
}
