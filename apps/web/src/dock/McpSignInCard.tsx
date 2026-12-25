// The card for an external MCP server that refused a call because its sign-in ended (handoff target mcp_sign_in). It
// starts the sign-in on the machine the thread runs on, for the account the call used. The host closes the card once that
// sign-in is done, so nothing here waits for it or says that it worked.
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { LockIcon } from "../components/solar/index.tsx";
import { openAppConnections } from "../app-connections/appConnectionsOpen.ts";
import { googleAppOf } from "../app-connections/googleApps.ts";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { useWebT } from "../i18n/index.ts";
import { BrowserDidNotOpen, oauthFailureKey } from "../McpOAuthRow.tsx";
import { isGoogleAiFailure, sharedMcpOAuthStore, systemBrowser, useMcpOAuth, type McpOAuthStore } from "../settings/mcp/mcpOAuthClient.ts";
import type { McpSignInTarget } from "./dockItems.ts";
import { QUIET_CARD_BUTTON } from "./requestCardStyles.ts";

export interface McpSignInCardProps {
  readonly target: McpSignInTarget;
  /** The machine the server is configured on, when it is not this window's host. */
  readonly machine?: MachineRef | null | undefined;
  readonly disabled: boolean;
  readonly onDismiss: () => Promise<void> | void;
  readonly store?: McpOAuthStore;
}

export function McpSignInCard({ target, machine, disabled, onDismiss, store }: McpSignInCardProps) {
  const t = useWebT();
  const oauth = store ?? sharedMcpOAuthStore(systemBrowser, machine?.nodeId);
  const snap = useMcpOAuth(oauth);
  // A sign-in of another account of this server can be waiting too, so only one started here counts.
  const [started, setStarted] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const [dismissFailed, setDismissFailed] = useState(false);
  const [clientId, setClientId] = useState("");
  const { server, accountId, moreAccess } = target;
  const account = accountId && accountId !== "default" ? accountId : null;
  const failure = started && snap.failure?.server === server ? snap.failure.code : null;
  const page = started && snap.authorization?.server === server ? snap.authorization : null;
  const busy = snap.busy !== null;
  // The server has no automatic client registration: ask for the client id the person has.
  const askClientId = failure === "registration_unavailable" || clientId.length > 0;

  // A Google app of this computer: App Connections asks first whether its content may go to the AI in use, and the host signs
  // in nowhere without that. It signs in the app's first account, so another one starts here until the host asks for it.
  const google = !machine && googleAppOf(server, null) !== null && (account === null || isGoogleAiFailure(failure));

  const signIn = () => {
    if (google) return openAppConnections(server);
    setStarted(true);
    void oauth.signIn(server, askClientId ? clientId : undefined, account ?? undefined);
  };
  const dismiss = async () => {
    setDismissing(true);
    setDismissFailed(false);
    try {
      await onDismiss();
    } catch {
      setDismissFailed(true);
    }
    setDismissing(false);
  };

  return (
    <section
      aria-label={t(moreAccess ? "dock.mcpSignIn.titleMoreAccess" : "dock.mcpSignIn.title", { server })}
      data-mcp-sign-in-card={server}
      className="flex w-full flex-col gap-2 px-3 py-2.5"
    >
      <div className="flex items-start gap-2">
        <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <LockIcon className="size-4" aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="break-words text-xs font-medium text-foreground">
            {t(moreAccess ? "dock.mcpSignIn.titleMoreAccess" : "dock.mcpSignIn.title", { server })}
          </h3>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {t(moreAccess ? "dock.mcpSignIn.bodyMoreAccess" : "dock.mcpSignIn.body")}
          </p>
          {account ? (
            <p className="mt-0.5 break-words text-xs text-muted-foreground">{t("dock.mcpSignIn.account", { account })}</p>
          ) : null}
          {page?.opened ? (
            <p role="status" className="mt-1.5 text-xs text-foreground">
              {t("settings.skillsMcp.oauth.pending")}
            </p>
          ) : null}
          {page && !page.opened ? (
            <div className="text-xs">
              <BrowserDidNotOpen url={page.url} />
            </div>
          ) : null}
          {failure ? (
            <p role="alert" className="mt-1.5 text-xs text-destructive">
              {t(oauthFailureKey(failure))}
            </p>
          ) : null}
          {dismissFailed ? (
            <p role="alert" className="mt-1.5 text-xs text-destructive">
              {t("handoff.error.update")}
            </p>
          ) : null}
          {askClientId && !page ? (
            <Input
              className="mt-1.5 max-w-xs"
              size="sm"
              aria-label={t("settings.skillsMcp.oauth.clientIdLabel")}
              placeholder={t("settings.skillsMcp.oauth.clientIdLabel")}
              value={clientId}
              autoComplete="off"
              spellCheck={false}
              disabled={disabled || busy}
              onChange={(event) => setClientId(event.currentTarget.value)}
            />
          ) : null}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="xs"
          variant={page ? "secondary" : "default"}
          className={page ? QUIET_CARD_BUTTON : undefined}
          disabled={disabled || busy || dismissing || (askClientId && clientId.trim().length === 0)}
          onClick={signIn}
        >
          {t(page || failure ? "settings.skillsMcp.oauth.signInAgain" : "settings.skillsMcp.oauth.signIn")}
        </Button>
        <Button size="xs" variant="secondary" className={QUIET_CARD_BUTTON} disabled={disabled || dismissing} onClick={() => void dismiss()}>
          {t("handoff.action.dismiss")}
        </Button>
      </div>
    </section>
  );
}
