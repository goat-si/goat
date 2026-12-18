// Fail-closed Vault / Login Credential Permission Gate.
// Refuses forwarding vault or login credentials into any session lacking explicit owner
// authorization bound to exact (sessionId, tabId, origin) within a bounded TTL.

import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError, isRecord } from "./protocol.ts";

export const DEFAULT_VAULT_GRANT_TTL_MS = 60_000;
export const MAX_VAULT_GRANT_TTL_MS = 300_000;
const MAX_ACTIVE_VAULT_GRANTS = 64;

const SENSITIVE_AUTH_HEADER_NAMES = new Set([
  "authorization",
  "proxy-authorization",
  "cookie",
  "x-api-key",
  "x-auth-token",
]);

export interface VaultSessionGrantInput {
  readonly sessionId: string;
  readonly tabId: number;
  readonly origin: string;
  readonly ownerAuthorized: boolean;
  readonly ttlMs?: number;
}

export interface VaultForwardCheckInput {
  readonly sessionId?: string;
  readonly tabId: number;
  readonly origin: string;
}

interface ActiveVaultGrant {
  readonly sessionId: string;
  readonly tabId: number;
  readonly origin: string;
  readonly expiresAtMs: number;
}

function normalizeHttpOrigin(rawOrigin: string): string | null {
  try {
    const parsed = new URL(rawOrigin);
    if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.origin === "null") {
      return null;
    }
    return parsed.origin.toLowerCase();
  } catch {
    return null;
  }
}

/**
 * Return true when a CDP command attempts to inject/forward credentials or auth headers.
 */
export function isCredentialForwardingCdpCommand(
  method: string,
  params?: Record<string, unknown>,
): boolean {
  if (method === "Fetch.continueWithAuth") {
    const resp = params?.["authChallengeResponse"];
    if (isRecord(resp) && resp["response"] === "ProvideCredentials") {
      return true;
    }
  }
  if (method === "Network.setExtraHTTPHeaders") {
    const headers = params?.["headers"];
    if (isRecord(headers)) {
      for (const name of Object.keys(headers)) {
        if (SENSITIVE_AUTH_HEADER_NAMES.has(name.trim().toLowerCase())) {
          return true;
        }
      }
    }
  }
  if (params !== undefined && (params["vaultCredential"] !== undefined || params["vaultSecretRef"] !== undefined)) {
    return true;
  }
  return false;
}

export class VaultPermissionGate {
  private readonly clock: ClockAdapter;
  private readonly grantsBySession = new Map<string, ActiveVaultGrant>();

  constructor(clock: ClockAdapter = SYSTEM_CLOCK) {
    this.clock = clock;
  }

  grantSession(input: VaultSessionGrantInput): {
    readonly sessionId: string;
    readonly tabId: number;
    readonly origin: string;
    readonly expiresAtMs: number;
  } {
    if (input.ownerAuthorized !== true) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused vault credential grant: explicit owner authorization is required.",
        nothingSent: true,
      });
    }
    const sessionId = input.sessionId.trim();
    if (sessionId.length === 0) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused vault credential grant: sessionId is required.",
        nothingSent: true,
      });
    }
    if (!Number.isInteger(input.tabId) || input.tabId < 0) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused vault credential grant: valid tabId is required.",
        nothingSent: true,
      });
    }
    const normalizedOrigin = normalizeHttpOrigin(input.origin);
    if (normalizedOrigin === null) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused vault credential grant: origin must be a valid http/https origin.",
        nothingSent: true,
      });
    }

    this.pruneExpired();
    if (
      !this.grantsBySession.has(sessionId) &&
      this.grantsBySession.size >= MAX_ACTIVE_VAULT_GRANTS
    ) {
      const oldest = this.grantsBySession.keys().next().value;
      if (oldest !== undefined) {
        this.grantsBySession.delete(oldest);
      }
    }

    const boundedTtl = Math.max(
      1_000,
      Math.min(MAX_VAULT_GRANT_TTL_MS, Math.floor(input.ttlMs ?? DEFAULT_VAULT_GRANT_TTL_MS)),
    );
    const expiresAtMs = this.clock.monoNow() + boundedTtl;
    const grant: ActiveVaultGrant = {
      sessionId,
      tabId: input.tabId,
      origin: normalizedOrigin,
      expiresAtMs,
    };
    this.grantsBySession.set(sessionId, grant);
    return grant;
  }

  assertAuthorizedForForward(input: VaultForwardCheckInput): void {
    this.pruneExpired();
    const normalizedOrigin = normalizeHttpOrigin(input.origin);
    if (normalizedOrigin === null) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: "Refused credential forwarding: target origin is invalid or restricted.",
        nothingSent: true,
      });
    }

    const now = this.clock.monoNow();
    if (input.sessionId !== undefined) {
      const grant = this.grantsBySession.get(input.sessionId.trim());
      if (
        !grant ||
        grant.expiresAtMs < now ||
        grant.tabId !== input.tabId ||
        grant.origin !== normalizedOrigin
      ) {
        throw new BridgeOperationError({
          code: "vault_permission_denied",
          message:
            "Refused forwarding vault/login credentials: session lacks explicit owner authorization for this tab and origin.",
          nothingSent: true,
        });
      }
      return;
    }

    // When invoked from CDP command layer without an explicit vault sessionId, require an active
    // owner-authorized grant matching the exact tabId + origin.
    for (const grant of this.grantsBySession.values()) {
      if (
        grant.expiresAtMs >= now &&
        grant.tabId === input.tabId &&
        grant.origin === normalizedOrigin
      ) {
        return;
      }
    }

    throw new BridgeOperationError({
      code: "vault_permission_denied",
      message:
        "Refused forwarding vault/login credentials: no active owner-authorized vault grant for this tab and origin.",
      nothingSent: true,
    });
  }

  revokeSession(sessionId: string): boolean {
    return this.grantsBySession.delete(sessionId.trim());
  }

  revokeForTab(tabId: number): number {
    let removed = 0;
    for (const [key, grant] of this.grantsBySession.entries()) {
      if (grant.tabId === tabId) {
        this.grantsBySession.delete(key);
        removed += 1;
      }
    }
    return removed;
  }

  revokeForTabExceptOrigin(tabId: number, allowedOrigin: string): number {
    const normalized = normalizeHttpOrigin(allowedOrigin);
    if (normalized === null) {
      return this.revokeForTab(tabId);
    }
    let removed = 0;
    for (const [key, grant] of this.grantsBySession.entries()) {
      if (grant.tabId === tabId && grant.origin !== normalized) {
        this.grantsBySession.delete(key);
        removed += 1;
      }
    }
    return removed;
  }

  revokeAll(): void {
    this.grantsBySession.clear();
  }

  activeGrantCount(): number {
    this.pruneExpired();
    return this.grantsBySession.size;
  }

  private pruneExpired(): void {
    const now = this.clock.monoNow();
    for (const [key, grant] of this.grantsBySession.entries()) {
      if (grant.expiresAtMs < now) {
        this.grantsBySession.delete(key);
      }
    }
  }
}
