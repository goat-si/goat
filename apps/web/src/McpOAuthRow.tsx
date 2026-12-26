// Sign-in row for one HTTP MCP server (W4-5 MCP OAuth gateway): the host signs in once, keeps and renews
// the token, and every engine reaches the server through GOAT. The sign-in always returns to this window's
// host on loopback; for another machine's server that host opens a listener for that sign-in alone and
// hands the answer to that machine, which keeps the tokens. Too many such sign-ins waiting at once are refused.
import type { MachineRef, McpOAuthConnection } from "@goat2/contracts-rs";
import { useRef, useState } from "react";
import { hasDesktopOpener, openInDesktopBrowser } from "./auth/browserTab.ts";
import { writeClipboardText } from "./bot-home/useCopyFeedback.ts";
import { useDeadlinePassed } from "./hooks/useDeadline.ts";
import { useWebT, type WebTranslationKey } from "./i18n/index.ts";
import { deadlineAfter } from "./lib/clock.ts";
import {
  sharedMcpOAuthStore,
  systemBrowser,
  useMcpOAuth,
  type McpOAuthFailure,
  type McpOAuthStore,
} from "./settings/mcp/mcpOAuthClient.ts";
import { openAppConnections } from "./app-connections/appConnectionsStore.ts";
import { googleAppOf } from "./app-connections/googleApps.ts";
import { SettingsRow } from "./components/settings/settingsLayout";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";

export function oauthFailureKey(code: McpOAuthFailure): WebTranslationKey {
  switch (code) {
    case "oauth_unsupported":
      return "settings.skillsMcp.oauth.error.unsupported";
    case "unsafe_endpoint":
      return "settings.skillsMcp.oauth.error.unsafe";
    case "pkce_unsupported":
      return "settings.skillsMcp.oauth.error.pkce";
    case "registration_unavailable":
      return "settings.skillsMcp.oauth.clientIdHint";
    case "too_many_sign_ins":
      return "settings.skillsMcp.oauth.error.tooMany";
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

function storeOrDefault(store: McpOAuthStore | undefined, machine: MachineRef | null | undefined): McpOAuthStore {
  if (store) return store;
  return sharedMcpOAuthStore(systemBrowser, machine?.nodeId);
}

const COPIED_MS = 2_000;

/**
 * Copies one text and says how it went. "copied" passes after two seconds; "failed" stays until the next try, so a
 * refused or missing clipboard is not missed. Both belong to the text they were about: another text starts clean.
 */
export function useCopyStatus(text: string | null): {
  readonly copied: boolean;
  readonly failed: boolean;
  readonly copy: () => void;
} {
  const [result, setResult] = useState<{ readonly text: string; readonly ok: boolean; readonly until: number } | null>(null);
  const shown = result !== null && result.text === text ? result : null;
  const expired = useDeadlinePassed(shown?.ok ? shown.until : null);
  const latest = useRef(0);
  const copy = () => {
    if (text === null) return;
    const request = ++latest.current;
    // Taken down first, so a second failure is shown and announced again.
    if (shown?.ok === false) setResult(null);
    const settle = (ok: boolean) => {
      if (latest.current === request) setResult({ text, ok, until: deadlineAfter(COPIED_MS) });
    };
    try {
      writeClipboardText(text).then(() => settle(true), () => settle(false));
    } catch {
      settle(false);
    }
  };
  return { copied: shown?.ok === true && !expired, failed: shown?.ok === false, copy };
}

/**
 * The browser did not open the sign-in page (#5572): a real link to it (a link the person clicks opens even where
 * scripted tabs are blocked; the desktop app hands it to the OS browser) and a copy of its address.
 */
export function BrowserDidNotOpen({ url }: { readonly url: string }) {
  const t = useWebT();
  const { copied, failed, copy } = useCopyStatus(url);
  return (
    <>
      <span role="alert" data-mcp-oauth-browser-failed="" className="mt-1.5 block">
        <span className="block text-destructive">{t("settings.skillsMcp.oauth.browserFailed")}</span>
        <span className="mt-1.5 flex items-center gap-2">
          <Button
            size="xs"
            variant="outline"
            render={<a href={url} target="_blank" rel="noopener noreferrer" />}
            onClick={(event) => {
              if (!hasDesktopOpener()) return;
              event.preventDefault();
              void openInDesktopBrowser(url);
            }}
          >
            {t("settings.skillsMcp.oauth.openPage")}
          </Button>
          <Button size="xs" variant="outline" onClick={copy}>
            {copied ? t("settings.skillsMcp.copied") : t("settings.skillsMcp.oauth.copyLink")}
          </Button>
        </span>
      </span>
      {failed ? (
        <span role="alert" data-mcp-oauth-copy-failed="" className="mt-1.5 block text-destructive">
          {t("settings.skillsMcp.copyFailed")}
        </span>
      ) : null}
    </>
  );
}

export function McpOAuthRow({
  server,
  url = null,
  store,
  machine,
}: {
  readonly server: string;
  /** Where the server is, which tells a Google app under any name. */
  readonly url?: string | null;
  readonly store?: McpOAuthStore;
  /** The machine the server is configured on, when it is not this window's host. */
  readonly machine?: MachineRef | null;
}) {
  const t = useWebT();
  const oauth = storeOrDefault(store, machine);
  const snap = useMcpOAuth(oauth);
  const [clientId, setClientId] = useState("");
  if (snap.phase === "unavailable" || snap.phase === "idle") return null;
  const conn = snap.connections[server];
  const state = conn?.state ?? "signed_out";
  const failure = snap.failure?.server === server ? snap.failure.code : null;
  const askClientId = failure === "registration_unavailable" || conn?.client === "static";
  const busy = snap.busy !== null;
  // Google content needs the person's agreement first, and App Connections asks for it on the computer that keeps the app.
  const google = googleAppOf(server, url);
  const elsewhere = google !== null && Boolean(machine);
  const page = state === "pending" && snap.authorization?.server === server ? snap.authorization : null;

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
          {elsewhere && state !== "connected" ? <span className="mt-1 block">{t("settings.skillsMcp.oauth.googleElsewhere")}</span> : null}
          {askClientId && google === null && state !== "connected" ? (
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
              {t(oauthFailureKey(failure))}
            </span>
          ) : null}
          {page && !page.opened && google === null ? <BrowserDidNotOpen url={page.url} /> : null}
        </span>
      }
      control={
        <div className="flex items-center gap-2">
          {state === "connected" ? null : (
            <Button
              size="xs"
              variant="outline"
              disabled={busy || elsewhere || (google === null && askClientId && clientId.trim().length === 0 && failure !== null)}
              onClick={() => { if (google !== null) openAppConnections(google); else void oauth.signIn(server, askClientId ? clientId : undefined); }}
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
