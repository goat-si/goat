// Cursor browser OAuth login, verification, cancellation and logout controller.
// Ported from GOAT v1 packages/provider-cursor/src/server/auth.ts:25-601 & driver.ts:195-243.

import type { SdkCredentialStore, SdkLoginOptions, SdkLoginResult } from "@cursor/sdk";
import type { ProviderAuthMethod, ProviderAuthState } from "@goat2/contracts-rs";

import type { EngineHost } from "../../engine.ts";
import { HelperError, type AuthCancelParams, type AuthStartParams, type AuthTargetParams } from "../../protocol.ts";
import { cursorVerificationUrl, normalizeCursorBackend, sameCursorBackend } from "./backend.ts";
import { FileCursorCredentialStore, InMemoryCursorCredentialStore } from "./credentialStore.ts";

export const CURSOR_AUTH_METHOD_ID = "browser";
export const AUTH_TIMEOUT_MS = 300_000;
export const VERIFY_TIMEOUT_MS = 30_000;

export const CURSOR_AUTH_METHODS: ReadonlyArray<ProviderAuthMethod> = [
  {
    id: CURSOR_AUTH_METHOD_ID,
    name: "Sign in with Cursor",
    description: null,
    type: "agent",
  },
];

// The SDK has no code distinguishing these failures, so classify by its fixed message prefixes
// (v1 auth.ts:28-39). Never return raw SDK messages, which can embed server text or tokens.
export function loginFailureDetail(cause: unknown): string {
  if (cause instanceof CursorAuthFlowError) return cause.detail;
  if (isCursorSdkError(cause)) {
    if (cause.message.startsWith("Login succeeded, but creating an SDK API key failed")) {
      return "Cursor signed you in but could not create an API key. Your team's settings may restrict API keys: ask a team admin, or add CURSOR_API_KEY in provider settings.";
    }
    if (cause.message.startsWith("Login failed or timed out")) {
      return "Cursor sign-in failed or timed out. Check that this machine can reach Cursor, then start sign-in again.";
    }
  }
  return "Cursor sign-in failed. Start sign-in again.";
}

class CursorAuthFlowError extends Error {
  readonly detail: string;
  constructor(detail: string) {
    super(detail);
    this.name = "CursorAuthFlowError";
    this.detail = detail;
  }
}

function isCursorSdkError(cause: unknown): cause is { name: string; message: string } {
  return (
    typeof cause === "object" &&
    cause !== null &&
    Reflect.get(cause, "name") === "CursorSdkError" &&
    typeof Reflect.get(cause, "message") === "string"
  );
}

function validSignInUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 16_384) return null;
  if (!/^https?:\/\//i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? trimmed : null;
  } catch {
    return null;
  }
}

function authState(
  instanceId: string,
  patch: Partial<ProviderAuthState> & Pick<ProviderAuthState, "phase">,
): ProviderAuthState {
  return {
    instanceId,
    flowId: null,
    authorizationUrl: null,
    expiresAt: null,
    message: null,
    methods: [...CURSOR_AUTH_METHODS],
    interaction: null,
    credentialOwner: "t3",
    ...patch,
  };
}

/**
 * Verify a newly minted OAuth API key against `/v1/me` on the expected Cursor backend
 * (v1 driver.ts:195-243 & auth.ts:312-325). Never echoes `apiKey` in errors.
 */
export async function verifyCursorApiKey(
  apiKey: string,
  backendUrl: string,
  currentBackendUrl: () => string | undefined,
  timeoutMs: number = VERIFY_TIMEOUT_MS,
): Promise<void> {
  const checkBackend = () => {
    if (!sameCursorBackend(currentBackendUrl(), backendUrl)) {
      throw new CursorAuthFlowError("Cursor backend changed during sign-in. Start sign-in again.");
    }
  };
  checkBackend();
  let verificationBase: string;
  try {
    verificationBase = cursorVerificationUrl(backendUrl);
  } catch {
    throw new CursorAuthFlowError("Could not verify the Cursor browser sign-in. Try again.");
  }
  let response: Response;
  try {
    response = await fetch(`${verificationBase}/v1/me`, {
      method: "GET",
      headers: { Authorization: `Bearer ${apiKey}` },
      signal: AbortSignal.timeout(timeoutMs),
      redirect: "error",
    });
  } catch {
    throw new CursorAuthFlowError("Could not verify the Cursor browser sign-in. Try again.");
  }
  if (response.status < 200 || response.status >= 300) {
    throw new CursorAuthFlowError("Could not verify the Cursor browser sign-in. Try again.");
  }
  checkBackend();
}

export interface CursorAuthRuntimeDeps {
  readonly login: (options: SdkLoginOptions) => Promise<SdkLoginResult>;
  readonly makePendingStore: () => SdkCredentialStore;
  readonly makePersistentStore?: (credentialPath: string) => SdkCredentialStore;
  readonly currentBackendUrl: () => string | undefined;
  readonly usesApiKey: () => boolean;
  readonly authTimeoutMs?: number;
  readonly verifyTimeoutMs?: number;
}

interface ActiveFlow {
  readonly id: string;
  readonly instanceId: string;
  readonly controller: AbortController;
  readonly timer: NodeJS.Timeout;
  readonly persistentStore: SdkCredentialStore;
  saveInFlight: Promise<void> | undefined;
  cancelled: boolean;
  timedOut: boolean;
  settled: boolean;
}

/**
 * Manages Cursor browser OAuth flows inside the engine-helper process.
 * One active login flow per helper process; cancellation guarantees no late credential write.
 */
export class CursorAuthController {
  private active: ActiveFlow | undefined;

  methods(): ReadonlyArray<ProviderAuthMethod> {
    return CURSOR_AUTH_METHODS;
  }

  start(
    params: AuthStartParams,
    host: EngineHost,
    deps: CursorAuthRuntimeDeps,
  ): ProviderAuthState {
    if (params.methodId != null && params.methodId !== CURSOR_AUTH_METHOD_ID) {
      throw new HelperError("unsupported", "The provider did not advertise this sign-in method.");
    }
    if (deps.usesApiKey()) {
      throw new HelperError(
        "bad_request",
        "Remove CURSOR_API_KEY from this provider's environment before using browser sign-in.",
      );
    }
    if (!params.credentialPath?.trim()) {
      throw new HelperError("start_failed", "Cursor credential store path is not configured.");
    }
    if (this.active !== undefined && !this.active.settled) {
      throw new HelperError("unavailable", "Cursor setup is already in progress.");
    }

    const timeoutMs = deps.authTimeoutMs ?? AUTH_TIMEOUT_MS;
    const verifyTimeoutMs = deps.verifyTimeoutMs ?? VERIFY_TIMEOUT_MS;
    const flowId = params.flowId.trim();
    if (!flowId) {
      throw new HelperError("bad_request", "missing flowId");
    }
    const expiresAt = new Date(Date.now() + timeoutMs).toISOString();
    const controller = new AbortController();
    const timer = setTimeout(() => {
      if (this.active !== flow || flow.settled) return;
      flow.timedOut = true;
      flow.settled = true;
      this.active = undefined;
      controller.abort();
      host.log("warn", "Cursor sign-in failed: Cursor sign-in expired. Start sign-in again.");
      host.emit({
        type: "auth_state",
        state: authState(params.instanceId, {
          phase: "failed",
          flowId,
          message: "Cursor sign-in expired. Start sign-in again.",
        }),
      });
    }, timeoutMs);
    timer.unref();

    const persistentStore = deps.makePersistentStore
      ? deps.makePersistentStore(params.credentialPath)
      : new FileCursorCredentialStore(params.credentialPath);
    const pendingStore = deps.makePendingStore();

    const flow: ActiveFlow = {
      id: flowId,
      instanceId: params.instanceId,
      controller,
      timer,
      persistentStore,
      saveInFlight: undefined,
      cancelled: false,
      timedOut: false,
      settled: false,
    };
    this.active = flow;

    const initial = authState(params.instanceId, {
      phase: "starting",
      flowId,
      expiresAt,
      message: "Starting Cursor sign-in.",
    });

    // Defer async work past the current tick so the `auth.start` RPC response is written before
    // any `auth_state` event frames.
    setImmediate(() => {
      void this.runLogin(flow, params, expiresAt, host, deps, pendingStore, persistentStore, verifyTimeoutMs);
    });

    return initial;
  }

  async cancel(params: AuthCancelParams): Promise<ProviderAuthState> {
    const flow = this.active;
    if (!flow || flow.settled || flow.id !== params.flowId || flow.instanceId !== params.instanceId) {
      throw new HelperError("unavailable", "This sign-in is no longer active in this client.");
    }
    flow.cancelled = true;
    flow.settled = true;
    clearTimeout(flow.timer);
    this.active = undefined;
    flow.controller.abort();
    // Wait for any in-flight persistent save and clear it before returning cancelled so a
    // following helper shutdown never exits before rollback completes.
    if (flow.saveInFlight !== undefined) {
      await flow.saveInFlight.catch(() => {});
      await flow.persistentStore.clear().catch(() => {});
    }
    return authState(params.instanceId, {
      phase: "cancelled",
      flowId: flow.id,
      message: "Cursor sign-in was cancelled.",
    });
  }

  async logout(
    params: AuthTargetParams,
    deps: Pick<CursorAuthRuntimeDeps, "usesApiKey">,
  ): Promise<ProviderAuthState> {
    if (deps.usesApiKey()) {
      throw new HelperError(
        "bad_request",
        "Remove CURSOR_API_KEY from this provider's environment to disconnect it.",
      );
    }
    if (this.active && !this.active.settled && this.active.instanceId === params.instanceId) {
      const flow = this.active;
      flow.cancelled = true;
      flow.settled = true;
      clearTimeout(flow.timer);
      this.active = undefined;
      flow.controller.abort();
      if (flow.saveInFlight !== undefined) {
        await flow.saveInFlight.catch(() => {});
      }
    }
    if (params.credentialPath?.trim()) {
      const store = new FileCursorCredentialStore(params.credentialPath);
      try {
        await store.clear();
      } catch {
        throw new HelperError("transport", "Could not clear the Cursor sign-in. Try again.");
      }
    }
    return authState(params.instanceId, {
      phase: "idle",
      message: "Signed out of Cursor.",
    });
  }

  private async runLogin(
    flow: ActiveFlow,
    params: AuthStartParams,
    expiresAt: string,
    host: EngineHost,
    deps: CursorAuthRuntimeDeps,
    pendingStore: SdkCredentialStore,
    persistentStore: SdkCredentialStore,
    verifyTimeoutMs: number,
  ): Promise<void> {
    const stillActive = () => this.active === flow && !flow.cancelled && !flow.timedOut && !flow.settled;
    try {
      const backendUrl = normalizeCursorBackend(deps.currentBackendUrl());
      await deps.login({
        backendUrl,
        openBrowser: false,
        store: pendingStore,
        signal: flow.controller.signal,
        apiKeyName: "GOAT - Cursor",
        onLoginUrl: (rawUrl: string) => {
          if (!stillActive()) return;
          const url = validSignInUrl(rawUrl);
          if (!url) return;
          host.emit({
            type: "auth_state",
            state: authState(params.instanceId, {
              phase: "waiting",
              flowId: flow.id,
              authorizationUrl: url,
              expiresAt,
              message: "Open the Cursor sign-in page and finish signing in. This page updates automatically.",
              interaction: {
                type: "browser",
                id: flow.id,
                url,
                requiresConsent: false,
              },
            }),
          });
        },
      });

      if (!stillActive()) return;

      host.emit({
        type: "auth_state",
        state: authState(params.instanceId, {
          phase: "verifying",
          flowId: flow.id,
          expiresAt,
          message: "Checking Cursor sign-in.",
        }),
      });

      const credentials = await pendingStore.load();
      if (!credentials) {
        throw new CursorAuthFlowError("Could not read the Cursor sign-in. Try again.");
      }
      if (!stillActive()) return;

      await verifyCursorApiKey(
        credentials.apiKey,
        credentials.backendUrl,
        deps.currentBackendUrl,
        verifyTimeoutMs,
      );

      // Re-check cancellation right before persisting so a cancelled login never saves.
      if (!stillActive()) return;

      const savePromise = persistentStore.save(credentials);
      flow.saveInFlight = savePromise;
      try {
        await savePromise;
      } catch {
        throw new CursorAuthFlowError("Could not save the Cursor sign-in. Try again.");
      } finally {
        if (flow.saveInFlight === savePromise) flow.saveInFlight = undefined;
      }

      if (!stillActive()) {
        await persistentStore.clear().catch(() => {});
        return;
      }

      flow.settled = true;
      clearTimeout(flow.timer);
      this.active = undefined;
      host.emit({
        type: "auth_state",
        state: authState(params.instanceId, {
          phase: "succeeded",
          flowId: flow.id,
          message: deps.usesApiKey()
            ? "Cursor sign-in saved, but CURSOR_API_KEY currently overrides it."
            : "Signed in with Cursor.",
        }),
      });
    } catch (cause) {
      if (!stillActive()) return;
      flow.settled = true;
      clearTimeout(flow.timer);
      this.active = undefined;
      const detail = loginFailureDetail(cause);
      // Only log the fixed detail; never log raw SDK errors or server text (v1 auth.ts:377-378).
      host.log("warn", `Cursor sign-in failed: ${detail}`);
      host.emit({
        type: "auth_state",
        state: authState(params.instanceId, {
          phase: "failed",
          flowId: flow.id,
          message: detail,
        }),
      });
    }
  }
}

export function defaultPendingStore(sdkInMemoryStore?: new () => SdkCredentialStore): SdkCredentialStore {
  return sdkInMemoryStore ? new sdkInMemoryStore() : new InMemoryCursorCredentialStore();
}
