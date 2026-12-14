// Settings › Connectors hook on mobile: communicates strictly single-hop with the paired host's
// owner-phone connectors router (`/api/connectors/*`) over the Pen HTTP tunnel (`penAwareFetch`).
import {
  APP_SCHEMES,
  MOBILE_APP_IDENTITY,
  PRODUCTION_SCHEME,
} from "@goat2/client/mobile-app-identity";
import type { EnvironmentId } from "@goat2/contracts";
import Constants from "expo-constants";
import { useEffect, useState } from "react";
import { Linking } from "react-native";

/**
 * Resolves the active mobile build's registered URL scheme from Expo config (`goat2`, `goat2-dev`,
 * or `goat2-preview`), matching `mobileOAuth.ts` without cross-feature imports.
 */
export function resolveCurrentMobileOAuthScheme(
  expoConfig:
    | {
        readonly scheme?: string | readonly string[];
        readonly extra?: { readonly appVariant?: unknown };
      }
    | null
    | undefined = Constants.expoConfig,
): string {
  const declared = expoConfig?.scheme;
  const first = typeof declared === "string" ? declared : declared?.[0];
  const normalized = first?.trim().toLowerCase();
  if (normalized && (APP_SCHEMES as readonly string[]).includes(normalized)) {
    return normalized;
  }
  const variant = expoConfig?.extra?.appVariant;
  if (variant === "development") return MOBILE_APP_IDENTITY.development.scheme;
  if (variant === "preview") return MOBILE_APP_IDENTITY.preview.scheme;
  return PRODUCTION_SCHEME;
}

import { PEN_HTTP_HOST, penAwareFetch } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";

export type MobileConnectorAccessLevel = "off" | "read_only" | "read_write";

export interface MobileConnectorManifestRecord {
  readonly id: string;
  readonly displayName: string;
  readonly catalogPresetId?: string;
  readonly enabled: boolean;
  readonly onboardingState: string;
  readonly surfaceHash?: string;
  readonly health: string;
  readonly healthDetail?: string;
  readonly spec: {
    readonly tierKind: string;
    readonly oauth_supported?: boolean;
  };
}

export interface MobileStandingGrantRecord {
  readonly grantId: string;
  readonly accountId: string;
  readonly connectorId: string;
  readonly action: string;
  readonly recipientOrTarget: string;
}

export interface MobileApprovalOrigin {
  readonly threadId: string;
  readonly parentThreadId?: string;
  readonly botName?: string;
  readonly role?: string;
  readonly depth: number;
}

export interface MobileBotConnectorBindings {
  readonly defaultAccess: MobileConnectorAccessLevel;
  readonly policyVersion: number;
  readonly connectors: Readonly<
    Record<
      string,
      | {
          readonly access: MobileConnectorAccessLevel;
          readonly allowedAccounts?: readonly string[];
        }
      | undefined
    >
  >;
}

export interface MobileConnectorBotSummary {
  readonly botId: string;
  readonly name: string;
  readonly role: string;
  readonly connectors?: MobileBotConnectorBindings;
}

export type MobileConnectorApprovalPreview =
  | {
      readonly kind: "install_preview";
      readonly approvalId: string;
      readonly approvalHash: string;
      readonly connectorId: string;
      readonly displayName: string;
      readonly serverUrl?: string;
      readonly command?: string;
      readonly args?: readonly string[];
      readonly allowedDomains: readonly string[];
      readonly scopes?: readonly string[];
      readonly readTools?: readonly string[];
      readonly writeTools?: readonly string[];
      readonly externalSendTools?: readonly string[];
      readonly origin?: MobileApprovalOrigin;
    }
  | {
      readonly kind: "draft_to_send";
      readonly approvalId: string;
      readonly approvalHash: string;
      readonly connectorId: string;
      readonly accountId: string;
      readonly fromLabel: string;
      readonly to: readonly string[];
      readonly cc: readonly string[];
      readonly bcc: readonly string[];
      readonly subject: string;
      readonly bodyPreview: string;
      readonly attachmentNames: readonly string[];
      readonly origin?: MobileApprovalOrigin;
    };

export interface MobileConnectorChannelSummary {
  readonly platform: string;
  readonly displayName: string;
  readonly connected: boolean;
  readonly settingsPath: string;
}

export interface MobileConnectorsSnapshot {
  readonly machineId: string;
  readonly isLocal: boolean;
  readonly connectors: readonly MobileConnectorManifestRecord[];
  readonly channels?: readonly MobileConnectorChannelSummary[];
  readonly standingGrants: readonly MobileStandingGrantRecord[];
  readonly pendingApprovals: readonly MobileConnectorApprovalPreview[];
}

export interface MobileConnectorApprovalDecisionRequest {
  readonly approvalId: string;
  readonly approvalHash: string;
  readonly approve: boolean;
}

export interface ParsedConnectorOAuthReturn {
  readonly scheme: string;
  readonly state: string;
  readonly result: "ok" | "cancelled" | "error";
}

/**
 * Parses a mobile connector OAuth return deep link (`<scheme>://oauth/connector-callback?state=...&result=...`).
 * Refuses unregistered schemes and rejects any URL that leaks raw tokens or authorization codes.
 */
export function parseConnectorOAuthReturnUrl(rawUrl: string): ParsedConnectorOAuthReturn | null {
  try {
    const parsed = new URL(rawUrl.trim());
    const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
    if (!(APP_SCHEMES as readonly string[]).includes(scheme)) {
      return null;
    }
    const route = `${parsed.host}${parsed.pathname}`.replace(/^\/+|\/+$/g, "").toLowerCase();
    if (route !== "oauth/connector-callback") return null;
    // Security invariant (P1-8): deep-link return MUST NOT carry raw tokens or OAuth codes.
    if (
      parsed.searchParams.has("access_token") ||
      parsed.searchParams.has("refresh_token") ||
      parsed.searchParams.has("code") ||
      parsed.hash.includes("token")
    ) {
      return null;
    }
    const state = parsed.searchParams.get("state")?.trim() ?? "";
    const result = parsed.searchParams.get("result")?.trim().toLowerCase() ?? "ok";
    if (!state) return null;
    if (result !== "ok" && result !== "cancelled" && result !== "error") return null;
    return { scheme, state, result };
  } catch {
    return null;
  }
}

export type MobileConnectorsState =
  | { readonly kind: "no_computer" }
  | { readonly kind: "loading" }
  | { readonly kind: "error"; readonly message: string }
  | {
      readonly kind: "ready";
      readonly environmentId: EnvironmentId;
      readonly snapshot: MobileConnectorsSnapshot;
      readonly bots: readonly MobileConnectorBotSummary[];
    };

export interface MobileConnectorsController {
  readonly state: MobileConnectorsState;
  readonly busyKey: string | null;
  readonly actionError: string | null;
  readonly refresh: () => void;
  readonly toggleConnector: (connectorId: string, enabled: boolean) => Promise<void>;
  readonly reconsentConnector: (
    connectorId: string,
    expectedSurfaceHash: string,
  ) => Promise<void>;
  readonly setBotScope: (
    botId: string,
    connectorId: string,
    access: MobileConnectorAccessLevel,
  ) => Promise<void>;
  readonly decideApproval: (req: MobileConnectorApprovalDecisionRequest) => Promise<void>;
  readonly revokeGrant: (grantId: string) => Promise<void>;
  readonly saveVaultSecret: (connectorId: string, slotName: string, value: string) => Promise<boolean>;
  readonly startOAuthLogin: (server: string, accountId?: string) => Promise<void>;
  readonly completeOAuthPaste: (stateToken: string, code: string) => Promise<boolean>;
  readonly revokeOAuth: (server: string) => Promise<void>;
}

async function hostConnectorRequest(
  environmentId: EnvironmentId,
  path: string,
  method: "GET" | "POST",
  body?: Record<string, unknown>,
): Promise<Response> {
  const url = `http://${PEN_HTTP_HOST}${path}`;
  return penAwareFetch(
    url,
    {
      method,
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    },
    (target, init) => fetch(target, init),
    { environmentId },
  );
}

async function postConnectorMutation(
  environmentId: EnvironmentId,
  path: string,
  body: Record<string, unknown>,
  formatStatusError: (status: string) => string,
  fallbackError: string,
): Promise<{ readonly ok: boolean; readonly data: unknown; readonly error: string | null }> {
  try {
    const resp = await hostConnectorRequest(environmentId, path, "POST", body);
    const data = await resp.json().catch(() => null);
    if (!resp.ok) {
      const msg =
        data && typeof data === "object" && "message" in data && typeof data.message === "string"
          ? data.message
          : formatStatusError(String(resp.status));
      return { ok: false, data, error: msg };
    }
    return { ok: true, data, error: null };
  } catch (err: unknown) {
    return {
      ok: false,
      data: null,
      error: err instanceof Error ? err.message : fallbackError,
    };
  }
}

export function useMobileConnectors(
  environmentId: EnvironmentId | null,
): MobileConnectorsController {
  const gt = useSafeGT();
  const [state, setState] = useState<MobileConnectorsState>(() =>
    environmentId ? { kind: "loading" } : { kind: "no_computer" },
  );
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [refreshNonce, setRefreshNonce] = useState(0);

  useEffect(() => {
    setActionError(null);
    setBusyKey(null);
    if (!environmentId) {
      setState({ kind: "no_computer" });
      return;
    }
    let cancelled = false;
    setState((prev) =>
      prev.kind === "ready" && prev.environmentId === environmentId ? prev : { kind: "loading" },
    );
    void Promise.all([
      hostConnectorRequest(environmentId, "/api/connectors/snapshot", "GET"),
      hostConnectorRequest(environmentId, "/api/connectors/bots", "GET").catch(() => null),
    ])
      .then(async ([resp, botsResp]) => {
        if (cancelled) return;
        const json = (await resp.json().catch(() => null)) as
          | MobileConnectorsSnapshot
          | { readonly message?: string }
          | null;
        if (cancelled) return;
        if (!resp.ok || !json || !("connectors" in json)) {
          const msg =
            (json && "message" in json && typeof json.message === "string" ? json.message : null) ??
            gt("Could not load connectors from this computer.");
          setState({ kind: "error", message: msg });
          return;
        }
        let bots: readonly MobileConnectorBotSummary[] = [];
        if (botsResp?.ok) {
          const botsJson = (await botsResp.json().catch(() => null)) as {
            readonly bots?: readonly MobileConnectorBotSummary[];
          } | null;
          if (botsJson && Array.isArray(botsJson.bots)) {
            bots = botsJson.bots;
          }
        }
        if (cancelled) return;
        setState({ kind: "ready", environmentId, snapshot: json, bots });
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setState({
          kind: "error",
          message:
            err instanceof Error
              ? err.message
              : gt("Could not reach this computer for connector settings."),
        });
      });
    return () => {
      cancelled = true;
    };
  }, [environmentId, refreshNonce, gt]);

  useEffect(() => {
    if (!environmentId) return;
    const subscription = Linking.addEventListener("url", ({ url }) => {
      const parsed = parseConnectorOAuthReturnUrl(url);
      if (!parsed) return;
      if (parsed.result === "error") {
        setActionError(gt("OAuth sign-in did not complete. Try again or use manual fallback."));
      } else {
        setActionError(null);
      }
      setRefreshNonce((n) => n + 1);
    });
    return () => {
      subscription.remove();
    };
  }, [environmentId, gt]);

  const refresh = () => {
    setActionError(null);
    setRefreshNonce((n) => n + 1);
  };

  const runPost = async (
    key: string,
    path: string,
    body: Record<string, unknown>,
  ): Promise<{ readonly ok: boolean; readonly data: unknown }> => {
    if (!environmentId) return { ok: false, data: null };
    setBusyKey(key);
    setActionError(null);
    const result = await postConnectorMutation(
      environmentId,
      path,
      body,
      (status) => gt("Request failed ({status}).", { status }),
      gt("Request failed."),
    );
    setBusyKey(null);
    if (!result.ok) {
      setActionError(result.error);
      return { ok: false, data: result.data };
    }
    setRefreshNonce((n) => n + 1);
    return { ok: true, data: result.data };
  };

  return {
    state,
    busyKey,
    actionError,
    refresh,
    toggleConnector: async (connectorId, enabled) => {
      await runPost(`toggle:${connectorId}`, "/api/connectors/update", { connectorId, enabled });
    },
    reconsentConnector: async (connectorId, expectedSurfaceHash) => {
      await runPost(`reconsent:${connectorId}`, "/api/connectors/update", {
        connectorId,
        reconsent: true,
        expectedSurfaceHash,
      });
    },
    setBotScope: async (botId, connectorId, access) => {
      await runPost(`scope:${botId}:${connectorId}`, "/api/connectors/bot-scope", {
        botId,
        connectorId,
        access,
      });
    },
    decideApproval: async (req) => {
      await runPost(`approve:${req.approvalId}`, "/api/connectors/approvals/approve", {
        approvalId: req.approvalId,
        approvalHash: req.approvalHash,
        approve: req.approve,
      });
    },
    revokeGrant: async (grantId) => {
      await runPost(`revoke:${grantId}`, "/api/connectors/standing-grants/revoke", { grantId });
    },
    saveVaultSecret: async (connectorId, slotName, value) => {
      const res = await runPost(`vault:${connectorId}`, "/api/connectors/vault-secret", {
        connectorId,
        slotName,
        value,
      });
      return res.ok;
    },
    startOAuthLogin: async (server, accountId) => {
      const mobileScheme = resolveCurrentMobileOAuthScheme();
      const res = await runPost(`oauth:${server}`, "/api/connectors/oauth/login", {
        server,
        ...(accountId ? { accountId } : {}),
        returnToMobileApp: true,
        mobileScheme,
      });
      if (!res.ok || !res.data || typeof res.data !== "object") return;
      const login = res.data as { readonly authorizationUrl?: string };
      if (!login.authorizationUrl) return;
      // Validate scheme + open system browser for OAuth; host completes token exchange on callback.
      if (
        (APP_SCHEMES as readonly string[]).includes(mobileScheme) &&
        login.authorizationUrl.startsWith("https://")
      ) {
        await Linking.openURL(login.authorizationUrl).catch(() => undefined);
      }
      setRefreshNonce((n) => n + 1);
    },
    completeOAuthPaste: async (stateToken, code) => {
      const res = await runPost("oauth:complete", "/api/connectors/oauth/complete", {
        state: stateToken.trim(),
        code: code.trim(),
      });
      return res.ok;
    },
    revokeOAuth: async (server) => {
      await runPost(`oauth-revoke:${server}`, "/api/connectors/oauth/revoke", { server });
    },
  };
}
