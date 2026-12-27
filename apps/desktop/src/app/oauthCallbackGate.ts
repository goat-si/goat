import { DESKTOP_OAUTH_CALLBACK_SCHEMES, ownCustomSchemeOf, type OAuthCallbackScheme } from "./deepLinks.ts";
import { isUntrustedSandboxShellPathname } from "../window/rendererNavigation.ts";

export { ownCustomSchemeOf };

const CONTROL_OR_WS = /[\s\u0000-\u001f\u007f]/;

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

export function isExactAppOrigin(candidateUrl: string | undefined, applicationUrl: string): boolean {
  if (typeof candidateUrl !== "string" || candidateUrl.length === 0 || CONTROL_OR_WS.test(candidateUrl)) return false;
  try {
    const app = new URL(applicationUrl);
    const cand = new URL(candidateUrl);
    if (app.host === "" || cand.host === "" || app.username || app.password || cand.username || cand.password) return false;
    if (cand.protocol !== app.protocol || cand.host !== app.host || isUntrustedSandboxShellPathname(cand.pathname)) return false;
    return app.protocol === "http:" || app.protocol === "https:" ? cand.origin === app.origin : true;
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
  let expiresAt: number | null = null;
  let armedSenderUrl: string | undefined;
  const clear = (): void => { expiresAt = null; armedSenderUrl = undefined; };
  const consumeActivation = () => {
    if (expiresAt === null || now() > expiresAt) { clear(); return { active: false, armedSenderUrl: undefined }; }
    const s = armedSenderUrl;
    clear();
    return { active: true, armedSenderUrl: s };
  };
  return {
    markActivated(senderFrameUrl?: string): void { expiresAt = now() + ttlMs; armedSenderUrl = senderFrameUrl; },
    isActivated(): boolean { return expiresAt !== null && now() <= expiresAt; },
    consumeActivation,
    consumeIfActive: () => consumeActivation().active,
    clear,
  };
}
