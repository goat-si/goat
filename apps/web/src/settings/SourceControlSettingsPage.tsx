// Settings › Source Control: live Git service detection (`forge_providers`), host worktree
// remote-origin toggle (`newWorktreesStartFromOrigin`), and read-only PR panel pointer.
import { useEffect, useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import type { ForgeProviderStatus } from "../host/wire.ts";
import type { PullRequestWatchPolicy } from "@goat2/contracts-rs";
import { DEFAULT_WATCH_POLICY, PullRequestWatchPolicyCard } from "./PullRequestWatchPolicyCard.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { SETTINGS_SOURCE_CONTROL_PATH } from "./SettingsMode.tsx";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import { SettingsScopeSentence } from "./settingsScope.tsx";
import { GithubAppSignInCard } from "./GithubAppSignInCard.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SettingRow,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";
import { SettingsSkeleton } from "./SettingsPageShell.tsx";

export { SETTINGS_SOURCE_CONTROL_PATH };

function providerPill(provider: ForgeProviderStatus): {
  readonly tone: PillTone;
  readonly key: "authenticated" | "signedOut" | "missing" | "unknown";
} {
  if (provider.status === "missing") return { tone: "muted", key: "missing" };
  if (provider.auth.status === "authenticated") return { tone: "ready", key: "authenticated" };
  if (provider.auth.status === "unauthenticated") return { tone: "needs", key: "signedOut" };
  return { tone: "muted", key: "unknown" };
}

export function SourceControlSettingsMain({
  hideScopeSentence = false,
  embedded = false,
}: {
  readonly hideScopeSentence?: boolean;
  readonly embedded?: boolean;
} = {}) {
  const webT = useWebT();
  const client = useClient();

  const [providers, setProviders] = useState<ReadonlyArray<ForgeProviderStatus>>([]);
  const [forgeLoading, setForgeLoading] = useState(true);
  const [forgeError, setForgeError] = useState<string | null>(null);

  const [savingWatch, setSavingWatch] = useState(false);
  const [watchError, setWatchError] = useState<string | null>(null);
  const [savingOrigin, setSavingOrigin] = useState(false);
  const [originError, setOriginError] = useState<string | null>(null);
  const [savingAccount, setSavingAccount] = useState(false);
  const [accountError, setAccountError] = useState<string | null>(null);

  // The scope generation whose live frame said whether it supports the watch policy (0: none since the last reset).
  const [watchCapabilityGeneration, setWatchCapabilityGeneration] = useState(0);
  const mountedRef = useRef(true);
  const forgeReqSeqRef = useRef(0);

  const {
    liveSettings: hostSettings,
    setLiveSettings: setHostSettings,
    status: settingsStatus,
    unavailableReason,
    isRemoteScope,
    isAllEnvironments,
    remoteMachine,
    targetLabel,
    scopeGeneration,
    savePatch,
  } = useScopedHostSettingsFeed({
    onReset: () => {
      setWatchCapabilityGeneration(0);
      setSavingWatch(false);
      setWatchError(null);
      setSavingOrigin(false);
      setOriginError(null);
      setSavingAccount(false);
      setAccountError(null);
    },
    onLiveFrame: () => {
      setWatchCapabilityGeneration(scopeGenRef.current);
      setOriginError(null);
    },
  });
  const scopeGenRef = useLatestRef(scopeGeneration);
  const originSaveSeqRef = useRef(0);
  // Another machine: its own git and forge CLIs and GitHub App sign-in run there when this home host forwards them
  // (host_status remoteSourceControl); an older home host would answer for itself, so the page only says where.
  const remoteSourceControl = useHostCapability(client, "remoteSourceControl") === true;
  const remoteTarget = isRemoteScope && !isAllEnvironments && remoteSourceControl ? remoteMachine : null;
  const forgeBlocked = isRemoteScope && !remoteTarget;
  const forgeInput = remoteTarget ? { machine: remoteTarget } : {};

  const fetchProviders = () => {
    if (forgeBlocked) return;
    const seq = ++forgeReqSeqRef.current;
    setForgeLoading(true);
    setForgeError(null);
    void client
      .forgeProviders(forgeInput)
      .then((res) => {
        if (!mountedRef.current || forgeReqSeqRef.current !== seq) return;
        setForgeLoading(false);
        if (res.ok) {
          setProviders(res.value?.forgeProviders ?? []);
          return;
        }
        setForgeError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        if (!mountedRef.current || forgeReqSeqRef.current !== seq) return;
        setForgeLoading(false);
        setForgeError(webT("app.hostRefused"));
      });
  };

  // oxlint-disable-next-line goat/react-effect-budget -- load forge provider discovery from HostClient on mount for local machine
  useEffect(() => {
    mountedRef.current = true;
    setProviders([]);
    if (forgeBlocked) {
      setForgeLoading(false);
      setForgeError(null);
      return () => {
        mountedRef.current = false;
      };
    }
    const seq = ++forgeReqSeqRef.current;
    setForgeLoading(true);
    setForgeError(null);
    void client
      .forgeProviders(forgeInput)
      .then((res) => {
        if (!mountedRef.current || forgeReqSeqRef.current !== seq) return;
        setForgeLoading(false);
        if (res.ok) {
          setProviders(res.value?.forgeProviders ?? []);
          return;
        }
        setForgeError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        if (!mountedRef.current || forgeReqSeqRef.current !== seq) return;
        setForgeLoading(false);
        setForgeError(webT("app.hostRefused"));
      });
    return () => {
      mountedRef.current = false;
    };
  }, [client, forgeBlocked, remoteTarget?.nodeId]);

  const startFromOrigin = hostSettings?.newWorktreesStartFromOrigin ?? true;
  const hostLive = settingsStatus === "live" && hostSettings !== null;
  const watchSupported = hostLive && watchCapabilityGeneration === scopeGeneration && hostSettings?.pullRequestWatchPolicySupported === true;

  const saveWatchPolicy = (policy: PullRequestWatchPolicy) => {
    if (!watchSupported || savingWatch || isAllEnvironments) return;
    const generation = scopeGenRef.current;
    setSavingWatch(true);
    setWatchError(null);
    void savePatch({ pullRequestWatchPolicy: policy }).then((result) => {
      if (!mountedRef.current || scopeGenRef.current !== generation) return;
      setSavingWatch(false);
      if (result.ok) setHostSettings((previous) => previous ? { ...previous, pullRequestWatchPolicy: policy } : previous);
      else setWatchError(result.error || webT("app.hostRefused"));
    }).catch(() => {
      if (!mountedRef.current || scopeGenRef.current !== generation) return;
      setSavingWatch(false);
      setWatchError(webT("app.hostRefused"));
    });
  };

  const chooseAccount = (host: string, login: string) => {
    if (!hostLive || savingAccount || !hostSettings || isAllEnvironments) return;
    const generation = scopeGenRef.current;
    setSavingAccount(true);
    setAccountError(null);
    void savePatch({ githubAccountChoicePatch: { [host]: login || null } }).then((result) => {
      if (!mountedRef.current || scopeGenRef.current !== generation) return;
      setSavingAccount(false);
      if (!result.ok) setAccountError(result.error || webT("app.hostRefused"));
    }).catch(() => {
      if (!mountedRef.current || scopeGenRef.current !== generation) return;
      setSavingAccount(false);
      setAccountError(webT("app.hostRefused"));
    });
  };

  const handleToggleStartFromOrigin = (next: boolean) => {
    if (!hostLive || savingOrigin) return;
    const startGen = scopeGenRef.current;
    const seq = ++originSaveSeqRef.current;
    setSavingOrigin(true);
    setOriginError(null);
    void savePatch({ newWorktreesStartFromOrigin: next })
      .then((res) => {
        if (!mountedRef.current || scopeGenRef.current !== startGen || originSaveSeqRef.current !== seq) {
          return;
        }
        setSavingOrigin(false);
        if (res.ok) {
          setHostSettings((prev) => (prev ? { ...prev, newWorktreesStartFromOrigin: next } : prev));
          return;
        }
        setOriginError(res.error || webT("app.hostRefused"));
      })
      .catch(() => {
        if (!mountedRef.current || scopeGenRef.current !== startGen || originSaveSeqRef.current !== seq) {
          return;
        }
        setSavingOrigin(false);
        setOriginError(webT("app.hostRefused"));
      });
  };

  const pillLabel = (key: "authenticated" | "signedOut" | "missing" | "unknown") => {
    if (key === "authenticated") return webT("settings.sourceControl.statusAuthenticated");
    if (key === "signedOut") return webT("settings.sourceControl.statusSignedOut");
    if (key === "missing") return webT("settings.sourceControl.statusMissing");
    return webT("settings.sourceControl.statusUnknown");
  };

  return (
    <div
      data-settings-page="source-control"
      style={{
        display: "flex",
        flex: embedded ? "none" : "1 1 0%",
        justifyContent: "center",
        minWidth: 0,
        ...(embedded ? {} : { overflow: "auto" }),
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 18,
          maxWidth: 720,
          padding: embedded ? "18px 28px 48px" : "28px 28px 48px",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {embedded ? (
            <h2 style={{ ...text(18, INK, 600), margin: 0 }}>{webT("settings.sourceControl.title")}</h2>
          ) : (
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.sourceControl.title")}</h1>
          )}
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.sourceControl.subtitle")}</p>
        </header>
        {hideScopeSentence ? null : <SettingsScopeSentence compact />}

        <PullRequestWatchPolicyCard value={hostSettings?.pullRequestWatchPolicy ?? DEFAULT_WATCH_POLICY}
          disabled={!watchSupported || savingWatch || isAllEnvironments} unsupported={hostLive && !watchSupported && !isAllEnvironments} save={saveWatchPolicy} error={watchError} />

        {/* Live Forge Providers */}
        <section aria-label={webT("settings.sourceControl.forgeTitle")} data-forge-providers-card="" style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.forgeTitle")}
            description={webT("settings.sourceControl.forgeSubtitle")}
            action={
              !forgeBlocked ? (
                <button
                  type="button"
                  disabled={forgeLoading}
                  onClick={fetchProviders}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(forgeLoading) }}
                >
                  {forgeLoading
                    ? webT("settings.sourceControl.refreshing")
                    : webT("settings.sourceControl.refresh")}
                </button>
              ) : undefined
            }
          />

          {forgeBlocked ? (
            <div data-forge-providers-remote-only="" style={text(12, MUTED)}>
              {webT("settings.sourceControl.remoteOnly", { target: targetLabel })}
            </div>
          ) : null}

          {!forgeBlocked && forgeError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={forgeError} />
            </div>
          ) : null}

          {forgeBlocked ? null : forgeLoading && providers.length === 0 ? (
            <SettingsSkeleton compact rows={2} label={webT("settings.sourceControl.loading")} />
          ) : providers.length === 0 ? (
            <div style={text(12, MUTED)}>{webT("settings.sourceControl.empty")}</div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column" }}>
              {providers.map((provider) => {
                const badge = providerPill(provider);
                return (
                  <div
                    key={provider.kind}
                    data-forge-provider={provider.kind}
                    style={{
                      borderTop: `1px solid ${LINE}`,
                      display: "flex",
                      flexDirection: "column",
                      gap: 6,
                      paddingBlock: 12,
                    }}
                  >
                    <div
                      style={{
                        alignItems: "center",
                        display: "flex",
                        flexWrap: "wrap",
                        gap: 10,
                        justifyContent: "space-between",
                      }}
                    >
                      <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                        <span style={text(13, INK, 600)}>{provider.label}</span>
                        {provider.executable ? (
                          <code style={{ ...text(12, MUTED), ...MONO_TEXT }}>{provider.executable}</code>
                        ) : null}
                      </div>
                      <StatusPill label={pillLabel(badge.key)} tone={badge.tone} dot />
                    </div>
                    <div
                      style={{
                        display: "flex",
                        flexWrap: "wrap",
                        gap: 16,
                        fontVariantNumeric: "tabular-nums",
                      }}
                    >
                      {provider.auth.account ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.accountLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.auth.account}</strong>
                        </span>
                      ) : null}
                      {provider.auth.host ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.hostLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.auth.host}</strong>
                        </span>
                      ) : null}
                      {provider.version ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.versionLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.version}</strong>
                        </span>
                      ) : null}
                    </div>
                    {provider.kind === "github" && provider.tokenDiagnostics ? (() => {
                      const diagnostic = provider.tokenDiagnostics;
                      const kind = diagnostic.kind === "classic" ? webT("settings.sourceControl.tokenClassic") :
                        diagnostic.kind === "fine-grained" ? webT("settings.sourceControl.tokenFineGrained") :
                        diagnostic.kind === "github-app" ? webT("settings.sourceControl.tokenApp") : webT("settings.sourceControl.tokenUnknown");
                      const details = diagnostic.missingScopes === undefined ? webT("settings.sourceControl.tokenScopesUnavailable") :
                        diagnostic.missingScopes.length ? webT("settings.sourceControl.tokenScopesMissing", { scopes: diagnostic.missingScopes.join(", ") }) :
                        webT("settings.sourceControl.tokenScopesComplete");
                      return <div data-github-token-diagnostics="" style={text(12, MUTED)}>{webT("settings.sourceControl.tokenDiagnostics", { kind, details })}</div>;
                    })() : null}
                    {provider.detail ? <div style={text(12, MUTED)}>{provider.detail}</div> : null}
                    {provider.kind === "github" && !isAllEnvironments ? Array.from(new Set([...Object.keys(hostSettings?.githubAccountChoices ?? {}), ...(provider.auth.accounts ?? []).map((entry) => entry.host)])).map((host) => {
                      const accounts = (provider.auth.accounts ?? []).filter((entry) => entry.host === host && entry.authenticated);
                      const selected = hostSettings?.githubAccountChoices?.[host] ?? "";
                      return <label key={host} style={text(12, MUTED)}>
                        {webT("settings.sourceControl.githubAccount")} ({host}){" "}
                        <select data-github-account-host={host} value={selected} disabled={!hostLive || savingAccount} onChange={(event) => chooseAccount(host, event.target.value)} style={{ ...SELECT_STYLE, ...disabledStyle(!hostLive || savingAccount) }}>
                          <option value="">{webT("settings.sourceControl.githubActiveAccount")}</option>
                          {selected && !accounts.some((entry) => entry.account === selected) ? <option value={selected}>{selected}</option> : null}
                          {accounts.map((entry) => <option key={entry.account} value={entry.account}>{entry.account}</option>)}
                        </select>
                      </label>;
                    }) : null}
                    {provider.kind === "github" && accountError ? <div role="alert" style={text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))")}>{accountError}</div> : null}
                    {provider.status === "missing" && provider.installHint ? (
                      <div style={text(12, FAINT)}>
                        {webT("settings.sourceControl.installHintLabel")}:{" "}
                        <code style={{ ...MONO_TEXT, color: MUTED }}>{provider.installHint}</code>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <GithubAppSignInCard
          key={remoteTarget?.nodeId ?? (isRemoteScope ? "remote" : "local")}
          isRemoteScope={isRemoteScope}
          targetLabel={targetLabel}
          remoteTarget={remoteTarget}
        />

        {/* Live Host Worktree Defaults */}
        <section aria-label={webT("settings.sourceControl.worktreesTitle")} style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.worktreesTitle")}
            description={webT("settings.sourceControl.worktreesSubtitle")}
          />
          <SettingRow
            label={webT("settings.sourceControl.startFromOriginTitle")}
            description={webT("settings.sourceControl.startFromOriginLine")}
            first
          >
            {savingOrigin ? (
              <span style={text(12, FAINT)}>{webT("settings.sourceControl.saving")}</span>
            ) : null}
            <Toggle
              label={webT("settings.sourceControl.startFromOriginTitle")}
              on={startFromOrigin}
              disabled={!hostLive || savingOrigin}
              onChange={handleToggleStartFromOrigin}
            />
          </SettingRow>
          {!hostLive ? (
            <div style={text(12, FAINT)}>
              {unavailableReason ?? webT("settings.sourceControl.hostOffline")}
            </div>
          ) : null}
          {originError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              {originError}
            </div>
          ) : null}
        </section>

        {/* Read-only pointer to per-thread Pull Requests panel */}
        <section aria-label={webT("settings.sourceControl.prPanelTitle")} style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.prPanelTitle")}
            description={webT("settings.sourceControl.prPanelLine")}
          />
        </section>
      </div>
    </div>
  );
}
