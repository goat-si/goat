// Settings › Source Control: GitHub App device sign-in on this host (forge lane L2,
// docs/design/forge-github-app.md). The host runs the device flow and keeps the token fresh; this card
// shows the code, polls the host's status while a sign-in is pending, and signs out.
import { useEffect, useEffectEvent, useRef, useState, type CSSProperties } from "react";
import { registerSignInReconciler } from "../auth/signInReconcile.ts";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import type { ForgeGithubAppAction, ForgeGithubAppHostStatus, ForgeGithubAppStatus, MachineRef } from "@goat2/contracts-rs";
import { useClient } from "../host/HostProvider.tsx";
import { useHostConnectionEpoch } from "../host/useHostConnectionEpoch.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { DANGER } from "./bot/ui.tsx";
import { CheckIcon, CopyIcon, ExternalLinkIcon } from "../solarEntry.ts";
import { openSafeExternalUrl, sanitizeExternalUrl } from "./AccountSignInSheet.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  StatusPill,
  SUBTLE_BOX_STYLE,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";
import { uiDateTimeFormat } from "../uiDateTime.ts";

/** How often the card re-reads the host status while a sign-in waits for the user on GitHub. */
export const GITHUB_APP_PENDING_POLL_MS = 2000;

const ROW: CSSProperties = {
  borderTop: `1px solid ${LINE}`,
  display: "flex",
  flexDirection: "column",
  gap: 8,
  paddingBlock: 12,
};
const ROW_BETWEEN: CSSProperties = {
  alignItems: "center",
  display: "flex",
  flexWrap: "wrap",
  gap: 10,
  justifyContent: "space-between",
};
const ACTIONS: CSSProperties = { alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 };
const INLINE: CSSProperties = { alignItems: "center", display: "inline-flex", gap: 6 };

export interface GithubAppSignInCardProps {
  readonly isRemoteScope: boolean;
  readonly targetLabel: string;
  /** The other machine this card signs in on (its host keeps the token; host_status remoteSourceControl). Null with
   * isRemoteScope: the home host cannot reach it, so the card says where to do it. */
  readonly remoteTarget?: MachineRef | null | undefined;
  /** Tests open links without the desktop bridge. */
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
}

function hostPill(host: ForgeGithubAppHostStatus): { readonly tone: PillTone; readonly key: "signedIn" | "pending" | "signedOut" } {
  if (host.state === "signedIn") return { tone: "ready", key: "signedIn" };
  if (host.state === "pending") return { tone: "info", key: "pending" };
  return { tone: "muted", key: "signedOut" };
}

export function GithubAppSignInCard({ isRemoteScope, targetLabel, remoteTarget = null, onOpenExternalUrl }: GithubAppSignInCardProps) {
  // Another machine this home host cannot run it on: only the notice.
  const blocked = isRemoteScope && !remoteTarget;
  const machine = isRemoteScope ? (remoteTarget ?? undefined) : undefined;
  const webT = useWebT();
  const locale = useWebLocale();
  const client = useClient();
  const connectionEpoch = useHostConnectionEpoch(client);
  const hostConnected = connectionEpoch >= 0;
  const [status, setStatus] = useState<ForgeGithubAppStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyHost, setBusyHost] = useState<string | null>(null);
  const [copyResult, setCopyResult] = useState<{ readonly code: string; readonly ok: boolean } | null>(null);
  const copyAttemptRef = useRef(0);
  const mountedRef = useRef(true);
  const seqRef = useRef(0);
  const scopeRef = useRef<{ readonly client: typeof client; readonly blocked: boolean; readonly nodeId: string | undefined } | null>(null);
  const needsReloadRef = useRef(false);
  // Counts finished status reads, so a failed read still schedules the next poll while pending.
  const [statusReads, setStatusReads] = useState(0);

  const run = (action: ForgeGithubAppAction, host?: string) => {
    const seq = ++seqRef.current;
    if (action !== "status") setBusyHost(host ?? null);
    else needsReloadRef.current = true;
    return client
      .forgeGithubApp(action, host, undefined, machine)
      .then((res) => {
        if (!mountedRef.current || seq !== seqRef.current) return;
        setLoading(false);
        setBusyHost(null);
        setStatusReads((n) => n + 1);
        if (res.ok && res.value?.forgeGithubApp) {
          needsReloadRef.current = false;
          setStatus(res.value.forgeGithubApp);
          setError(null);
          return;
        }
        needsReloadRef.current = true;
        setError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        if (!mountedRef.current || seq !== seqRef.current) return;
        setLoading(false);
        setBusyHost(null);
        needsReloadRef.current = true;
        setStatusReads((n) => n + 1);
        setError(webT("app.hostRefused"));
      });
  };

  // oxlint-disable-next-line goat/react-effect-budget -- read the host's GitHub App sign-in status on mount, host swap, and reconnect
  useEffect(() => {
    mountedRef.current = true;
    const prevScope = scopeRef.current;
    const scopeChanged =
      prevScope === null ||
      prevScope.client !== client ||
      prevScope.blocked !== blocked ||
      prevScope.nodeId !== machine?.nodeId;
    scopeRef.current = { client, blocked, nodeId: machine?.nodeId };

    if (scopeChanged) {
      seqRef.current += 1;
      setStatus(null);
      setError(null);
      setBusyHost(null);
      copyAttemptRef.current += 1;
      setCopyResult(null);
      if (blocked) {
        needsReloadRef.current = false;
        setLoading(false);
      } else if (hostConnected) {
        setLoading(true);
        void run("status");
      } else {
        needsReloadRef.current = true;
        setLoading(false);
        setError(webT("app.hostRefused"));
      }
    } else if (!blocked && hostConnected && needsReloadRef.current) {
      setError(null);
      void run("status");
    }

    return () => {
      mountedRef.current = false;
    };
  }, [client, blocked, machine?.nodeId, connectionEpoch]);

  const pending = status?.hosts.some((h) => h.state === "pending") ?? false;
  const reconcileStatus = useEffectEvent(() => run("status"));
  const hasPending = useEffectEvent(() => pending);
  // oxlint-disable-next-line goat/react-effect-budget -- reconcile a pending sign-in when the window becomes active
  useEffect(() => {
    if (blocked) return;
    return registerSignInReconciler("githubApp", reconcileStatus, hasPending);
  }, [blocked, client, machine?.nodeId]);
  // oxlint-disable-next-line goat/react-effect-budget -- poll the host while a device sign-in waits for the user on GitHub; stops when it ends
  useEffect(() => {
    if (!pending || blocked) return;
    const timer = setTimeout(() => void run("status"), GITHUB_APP_PENDING_POLL_MS);
    return () => clearTimeout(timer);
  }, [pending, status, statusReads, blocked]);

  const copy = (code: string) => {
    const attempt = ++copyAttemptRef.current;
    const settle = (ok: boolean) => {
      if (mountedRef.current && attempt === copyAttemptRef.current) setCopyResult({ code, ok });
    };
    setCopyResult(null);
    writeClipboardText(code).then(() => settle(true), () => settle(false));
  };

  const timeFormat = (ms: number) => {
    try {
      return uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }, locale).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  };

  const pillLabel = (key: "signedIn" | "pending" | "signedOut") =>
    key === "signedIn"
      ? webT("settings.sourceControl.githubApp.signedIn")
      : key === "pending"
        ? webT("settings.sourceControl.githubApp.pending")
        : webT("settings.sourceControl.githubApp.signedOut");

  const title = status?.appName
    ? webT("settings.sourceControl.githubApp.titleNamed", { app: status.appName })
    : webT("settings.sourceControl.githubApp.title");
  const installUrl = status?.installUrl;

  return (
    <section aria-label={title} data-github-app-card="" style={CARD_STYLE}>
      <CardHeader title={title} description={webT("settings.sourceControl.githubApp.subtitle")} />

      {blocked ? (
        <div data-github-app-remote-only="" style={text(12, MUTED)}>
          {webT("settings.sourceControl.githubApp.remoteOnly", { target: targetLabel })}
        </div>
      ) : loading && status === null ? (
        <div role="status" style={text(12, MUTED)}>
          {webT("settings.sourceControl.githubApp.loading")}
        </div>
      ) : status && !status.configured ? (
        <div data-github-app-unavailable="" style={text(12, MUTED)}>
          {webT("settings.sourceControl.githubApp.notConfigured")}{" "}
          {status.unavailableReason ? <span style={text(12, FAINT)}>{status.unavailableReason}</span> : null}
        </div>
      ) : null}

      {!blocked && error ? (
        <div style={{ ...ROW_BETWEEN, gap: 10 }}>
          <span role="alert" style={text(12, DANGER)}><HostErrorText message={error} /></span>
          <button
            type="button"
            data-github-app-retry=""
            onClick={() => {
              setError(null);
              if (status === null) setLoading(true);
              void run("status");
            }}
            style={SECONDARY_BUTTON}
          >
            {webT("status.action.retry")}
          </button>
        </div>
      ) : null}

      {!blocked && status?.configured ? (
        <div style={{ display: "flex", flexDirection: "column" }}>
          {status.hosts.map((host) => {
            const pill = hostPill(host);
            const prompt = host.prompt;
            const busy = busyHost === host.host;
            const copyState = prompt && copyResult?.code === prompt.userCode ? copyResult : null;
            const verification = sanitizeExternalUrl(host.prompt?.verificationUri ?? null);
            const reviewUrl = sanitizeExternalUrl("https://" + host.host + "/settings/apps/authorizations");
            const failed =
              host.lastResult !== undefined &&
              host.lastResult.outcome !== "signedIn" &&
              host.lastResult.outcome !== "signedOut" &&
              host.lastResult.outcome !== "cancelled";
            return (
              <div key={host.host} data-github-app-host={host.host} style={ROW}>
                <div style={ROW_BETWEEN}>
                  <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                    <span style={text(13, INK, 600)}>{host.host}</span>
                    {host.account ? (
                      <span data-github-app-account="" style={text(12, MUTED)}>
                        {webT("settings.sourceControl.githubApp.signedInAs", { account: host.account })}
                      </span>
                    ) : null}
                  </div>
                  <StatusPill label={pillLabel(pill.key)} tone={pill.tone} dot />
                </div>

                {host.state === "pending" && prompt ? (
                  <div data-github-app-prompt="" style={{ ...SUBTLE_BOX_STYLE, display: "flex", flexDirection: "column", gap: 8 }}>
                    <div style={text(12, MUTED)}>{webT("settings.sourceControl.githubApp.enterCode", { host: host.host })}</div>
                    <div style={ROW_BETWEEN}>
                      <code data-github-app-code="" style={{ ...MONO_TEXT, ...text(18, INK, 600), letterSpacing: "0.08em" }}>
                        {prompt.userCode}
                      </code>
                      <div style={ACTIONS}>
                        <button type="button" onClick={() => copy(prompt.userCode)} style={SECONDARY_BUTTON}>
                          <span style={INLINE}>
                            {copyState?.ok ? <CheckIcon size={14} /> : <CopyIcon size={14} />}
                            {copyState?.ok
                              ? webT("settings.sourceControl.githubApp.copied")
                              : webT("settings.sourceControl.githubApp.copyCode")}
                          </span>
                        </button>
                        {verification ? (
                          <button
                            type="button"
                            data-github-app-open=""
                            onClick={() => openSafeExternalUrl(verification, onOpenExternalUrl)}
                            style={PRIMARY_BUTTON}
                          >
                            <span style={INLINE}>
                              <ExternalLinkIcon size={14} />
                              {webT("settings.sourceControl.githubApp.openGithub")}
                            </span>
                          </button>
                        ) : null}
                      </div>
                    </div>
                    {copyState && !copyState.ok ? (
                      <div role="alert" data-github-app-copy-failed="" style={text(12, DANGER)}>
                        {webT("settings.sourceControl.githubApp.copyFailed")}
                      </div>
                    ) : null}
                    <div style={text(12, FAINT)}>
                      {webT("settings.sourceControl.githubApp.codeExpires", { time: timeFormat(prompt.expiresAt) })}
                    </div>
                  </div>
                ) : null}

                {host.state === "signedIn" && host.accessExpiresAt !== undefined ? (
                  <div style={text(12, FAINT)}>
                    {webT("settings.sourceControl.githubApp.renews", { time: timeFormat(host.accessExpiresAt) })}
                  </div>
                ) : null}

                {host.lastResult && host.state !== "pending" ? (
                  <div
                    data-github-app-result={host.lastResult.outcome}
                    role={failed ? "alert" : "status"}
                    style={text(12, failed ? DANGER : MUTED)}
                  >
                    {host.lastResult.message}
                  </div>
                ) : null}

                <div style={ACTIONS}>
                  {host.state === "pending" ? (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void run("cancel", host.host)}
                      style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                    >
                      {webT("settings.sourceControl.githubApp.cancel")}
                    </button>
                  ) : host.state === "signedIn" ? (
                    <>
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void run("signOut", host.host)}
                        style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                      >
                        {webT("settings.sourceControl.githubApp.signOut")}
                      </button>
                      {reviewUrl ? (
                        <button
                          type="button"
                          onClick={() => openSafeExternalUrl(reviewUrl, onOpenExternalUrl)}
                          style={SECONDARY_BUTTON}
                        >
                          <span style={INLINE}>
                            <ExternalLinkIcon size={14} />
                            {webT("settings.sourceControl.githubApp.reviewAccess")}
                          </span>
                        </button>
                      ) : null}
                    </>
                  ) : (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void run("start", host.host)}
                      style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
                    >
                      {busy ? webT("settings.sourceControl.githubApp.starting") : webT("settings.sourceControl.githubApp.signIn")}
                    </button>
                  )}
                </div>
              </div>
            );
          })}
          {installUrl ? (
            <div style={{ ...ROW, ...text(12, MUTED) }}>
              <span>
                {webT("settings.sourceControl.githubApp.installHint")}{" "}
                <button
                  type="button"
                  onClick={() => openSafeExternalUrl(installUrl, onOpenExternalUrl)}
                  style={{ ...SECONDARY_BUTTON, marginLeft: 4 }}
                >
                  {webT("settings.sourceControl.githubApp.install")}
                </button>
              </span>
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
