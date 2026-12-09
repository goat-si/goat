// Sign-in row for one HTTP MCP server (W4-5 MCP OAuth gateway): the host signs in once, keeps and renews
// the token, and every engine reaches the server through GOAT. Shown only for this machine's own servers:
// the sign-in returns to this host's loopback port.
import type { McpOAuthConnection } from "@goat2/contracts-rs";
import { useState } from "react";
import { useWebT, type WebTranslationKey } from "../../../i18n/index.ts";
import {
  safeAuthorizationUrl,
  sharedMcpOAuthStore,
  useMcpOAuth,
  type McpOAuthFailure,
  type McpOAuthStore,
} from "../../../settings/mcp/mcpOAuthClient.ts";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import { openExternalUrl } from "./surfaces";

function failureKey(code: McpOAuthFailure): WebTranslationKey {
  switch (code) {
    case "oauth_unsupported":
      return "settings.skillsMcp.oauth.error.unsupported";
    case "unsafe_endpoint":
      return "settings.skillsMcp.oauth.error.unsafe";
    case "pkce_unsupported":
      return "settings.skillsMcp.oauth.error.pkce";
    case "registration_unavailable":
      return "settings.skillsMcp.oauth.clientIdHint";
    default:
      return "settings.skillsMcp.oauth.error.generic";
  }
}

function issuerHost(conn: McpOAuthConnection | undefined): string {
  if (!conn?.issuer) return "";
  try {
    return new URL(conn.issuer).host;
  } catch {
    return conn.issuer;
  }
}

let defaultStore: McpOAuthStore | null = null;

function storeOrDefault(store: McpOAuthStore | undefined): McpOAuthStore {
  if (store) return store;
  defaultStore ??= sharedMcpOAuthStore((url) => {
    const safe = safeAuthorizationUrl(url);
    if (safe) void openExternalUrl(safe).catch(() => window.open(safe, "_blank", "noopener,noreferrer"));
  });
  return defaultStore;
}

export function McpOAuthRow({
  server,
  store,
}: {
  readonly server: string;
  readonly store?: McpOAuthStore;
}) {
  const t = useWebT();
  const oauth = storeOrDefault(store);
  const snap = useMcpOAuth(oauth);
  const [clientId, setClientId] = useState("");
  if (snap.phase === "unavailable" || snap.phase === "idle") return null;
  const conn = snap.connections[server];
  const state = conn?.state ?? "signed_out";
  const failure = snap.failure?.server === server ? snap.failure.code : null;
  const askClientId = failure === "registration_unavailable" || conn?.client === "static";
  const busy = snap.busy !== null;

  const description =
    state === "connected"
      ? t("settings.skillsMcp.oauth.connected", { issuer: issuerHost(conn) })
      : state === "pending"
        ? t("settings.skillsMcp.oauth.pending")
        : state === "needs_sign_in"
          ? t("settings.skillsMcp.oauth.needsSignIn")
          : t("settings.skillsMcp.oauth.signedOut");

  return (
    <SettingsRow
      title={t("settings.skillsMcp.oauth.title")}
      data-mcp-oauth-state={state}
      description={
        <span className="block">
          <span>{description}</span>
          {askClientId && state !== "connected" ? (
            <span className="mt-1.5 flex items-center gap-2">
              <Input
                size="sm"
                aria-label={t("settings.skillsMcp.oauth.clientIdLabel")}
                placeholder={t("settings.skillsMcp.oauth.clientIdLabel")}
                value={clientId}
                autoComplete="off"
                spellCheck={false}
                onChange={(event) => setClientId(event.currentTarget.value)}
              />
            </span>
          ) : null}
          {failure ? (
            <span role="alert" className="mt-1 block text-destructive">
              {t(failureKey(failure))}
            </span>
          ) : null}
        </span>
      }
      control={
        <div className="flex items-center gap-2">
          {state === "connected" ? null : (
            <Button
              size="xs"
              variant="outline"
              disabled={busy || (askClientId && clientId.trim().length === 0 && failure !== null)}
              onClick={() => void oauth.signIn(server, askClientId ? clientId : undefined)}
            >
              {state === "signed_out"
                ? t("settings.skillsMcp.oauth.signIn")
                : t("settings.skillsMcp.oauth.signInAgain")}
            </Button>
          )}
          {state === "connected" || state === "needs_sign_in" ? (
            <Button size="xs" variant="outline" disabled={busy} onClick={() => void oauth.signOut(server)}>
              {t("settings.skillsMcp.oauth.signOut")}
            </Button>
          ) : null}
        </div>
      }
    />
  );
}
