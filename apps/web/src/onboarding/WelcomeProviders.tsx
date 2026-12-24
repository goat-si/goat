import "../i18n/groups/providers.ts";
import { useRef, useState, useSyncExternalStore, type MouseEvent } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useAction, useProviderCall, useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import { findCatalogModel, isStartableProviderEntry, type Selection } from "../providers/defaultSelection.ts";
import { ProviderDetail } from "../providers/ProviderDetail.tsx";
import { iconOf, providerState, title } from "../providers/view.ts";
import { Logo } from "../providers/ui.tsx";
import type { ProviderInstallState, ServerProviderEntry } from "../providers/wire.ts";
import { openSafeExternalUrl } from "../settings/safeExternalUrl.ts";
import { hasDesktopOpener } from "../auth/signInTab.ts";
import { CheckIcon, CopyIcon, RefreshCwIcon } from "../components/solar/index.tsx";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import "./welcomeProviders.css";
import {
  welcomeCliInstallCommand,
  welcomeCliSignInCommand,
  welcomeDetectionBadge,
  welcomeInstallState,
  welcomeProgressSummary,
  welcomeRows,
  welcomeStatus,
  type WelcomeInstallState,
} from "./welcomeProviders.logic.ts";
import { readWelcomeSettings, setWelcomeDefault } from "./welcomeSettings.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import type { HostClient } from "../host/client.ts";

const NAMES: Readonly<Record<string, string>> = { claudeAgent: "Claude", codex: "Codex", antigravity: "Antigravity" };
const GUIDES: Readonly<Record<string, string>> = {
  claudeAgent: "https://code.claude.com/docs/en/setup",
  codex: "https://developers.openai.com/codex/quickstart/",
  antigravity: "https://antigravity.google/docs/getting-started?tab=cli",
};

function installPhaseLabel(
  tr: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
  name: string,
  state: Extract<WelcomeInstallState, { kind: "installing" }>,
): string {
  if (state.message && state.percent === null) return state.message;
  const target = state.version ? `${name} ${state.version}` : name;
  const keys: readonly [WebTranslationKey, WebTranslationKey] =
    state.phase === "downloading"
      ? ["providers.install.downloading", "providers.install.downloadingPercent"]
      : state.phase === "extracting"
        ? ["providers.install.unpacking", "providers.install.unpackingPercent"]
        : ["providers.install.verifying", "providers.install.verifyingPercent"];
  return state.percent === null
    ? tr(keys[0], { name: target })
    : tr(keys[1], { name: target, percent: state.percent });
}

/** The default the host holds, read once per live connection: null until it answered, so a pending or failed read never
 * looks like "nothing saved", and a reconnect starts unknown again. */
function savedDefaultSource(client: HostClient, live: boolean) {
  let answer: { readonly selection: Selection | null } | null = null;
  return {
    client,
    live,
    get: () => answer,
    subscribe: (notify: () => void) => {
      let active = true;
      if (live) {
        void readWelcomeSettings(client).then((result) => {
          if (!active || !result.ok) return;
          answer = { selection: result.value.defaultModelSelection ?? null };
          notify();
        });
      }
      return () => { active = false; };
    },
  };
}

export function WelcomeProviders({ onContinue, onBack }: { readonly onContinue: () => void; readonly onBack?: (() => void) | undefined }) {
  const tr = useWebT();
  const client = useClient();
  const entries = useProviderEntries();
  const feed = useProviderFeed();
  const call = useProviderCall();
  const act = useAction();
  const inFlightRef = useRef<string | null>(null);
  const [detail, setDetail] = useState<string | null>(null);
  const [manual, setManual] = useState<string | null>(null);
  const [authUrl, setAuthUrl] = useState<string | null>(null);
  const [copyState, setCopyState] = useState<"copied" | "failed" | null>(null);
  const [copiedCmd, setCopiedCmd] = useState<Readonly<Record<string, "copied" | "failed">>>({});
  const [pendingInstallId, setPendingInstallId] = useState<string | null>(null);
  const [startedInstallIds, setStartedInstallIds] = useState<Readonly<Record<string, true>>>({});
  const [opIdsByInstance, setOpIdsByInstance] = useState<Readonly<Record<string, string>>>({});
  const [rowErrors, setRowErrors] = useState<Readonly<Record<string, string>>>({});
  // What the person picked here; null until they do.
  const [choice, setChoice] = useState<string | null>(null);
  const [model, setModel] = useState<string | null>(null);
  const [checkError, setCheckError] = useState<string | null>(null);

  const current = entries?.find((e) => e.instanceId === detail);
  const available = feed?.status === "live";
  const isChecking = feed === null || feed.status === "idle" || feed.status === "connecting";
  const feedFailed = !available && !isChecking;
  const [source, setSource] = useState(() => savedDefaultSource(client, available));
  if (source.client !== client || source.live !== available) {
    setSource(savedDefaultSource(client, available));
    // A check that failed while the host was away says nothing once it is back; any other failure stays on screen.
    if (available && checkError !== null) {
      if (act.error === checkError) act.setError(null);
      setCheckError(null);
    }
  }
  const saved = useSyncExternalStore(source.subscribe, source.get, source.get);
  const rows = welcomeRows(available ? entries ?? [] : []);
  const summary = welcomeProgressSummary(rows, available);
  // Only what a new thread could start on: an account the host refuses is not offered as the default.
  const readyWithModels = (entries ?? []).filter((e) => welcomeStatus(e) === "connected" && isStartableProviderEntry(e) && e.probe.models.length > 0);
  const canChooseDefault = available && readyWithModels.length > 0;
  // Preselect what the person already saved, or the first ready provider when nothing is saved. An unknown or
  // unready saved default preselects nothing: one click on the primary button must never replace it unseen.
  const presetId = saved === null ? null : saved.selection ? saved.selection.instanceId : readyWithModels[0]?.instanceId ?? null;
  const selected = readyWithModels.find((e) => e.instanceId === (choice ?? presetId));
  const savedHere = saved?.selection && saved.selection.instanceId === selected?.instanceId ? saved.selection : null;
  const savedModel = savedHere ? findCatalogModel(selected?.probe.models, savedHere.model) : undefined;
  const providerDefault = selected?.probe.models.find((m) => m.isDefault) ?? selected?.probe.models[0];
  const selectedModel =
    model !== null ? selected?.probe.models.find((m) => m.slug === model) : saved === null ? undefined : savedHere ? savedModel : providerDefault;
  // Leaving is possible while a check runs (and its button keeps the focus); only an action that changes something holds the step.
  const locked = act.busy !== null && act.busy !== "refresh";

  const openExternal = (url: string) => (event: MouseEvent<HTMLAnchorElement>) => {
    if (!hasDesktopOpener()) return;
    event.preventDefault();
    openSafeExternalUrl(url);
  };

  const runGuarded = (key: string, fn: () => Promise<void>) => {
    if (inFlightRef.current !== null) return;
    inFlightRef.current = key;
    void act.run(key, fn).finally(() => {
      if (inFlightRef.current === key) inFlightRef.current = null;
    });
  };

  const copyCommandText = (key: string, text: string) => {
    void (async () => {
      try {
        await navigator.clipboard.writeText(text);
        setCopiedCmd((prev) => ({ ...prev, [key]: "copied" }));
      } catch {
        setCopiedCmd((prev) => ({ ...prev, [key]: "failed" }));
      }
    })();
  };

  const start = (entry: ServerProviderEntry, action: "install" | "connect") =>
    runGuarded(`${action}:${entry.instanceId}`, async () => {
      setManual(null);
      setAuthUrl(null);
      setRowErrors((prev) => {
        if (!(entry.instanceId in prev)) return prev;
        const next = { ...prev };
        delete next[entry.instanceId];
        return next;
      });
      if (action === "install") {
        setPendingInstallId(entry.instanceId);
        setOpIdsByInstance((prev) => {
          if (!(entry.instanceId in prev)) return prev;
          const next = { ...prev };
          delete next[entry.instanceId];
          return next;
        });
        await (async () => {
          try {
            const result = await call<ProviderInstallState | undefined>("providerInstall.start", { instanceId: entry.instanceId });
            setStartedInstallIds((prev) => ({ ...prev, [entry.instanceId]: true }));
            if (result?.operationId) {
              setOpIdsByInstance((prev) => ({ ...prev, [entry.instanceId]: result.operationId ?? "" }));
            }
          } catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            setRowErrors((prev) => ({ ...prev, [entry.instanceId]: message }));
            throw error;
          }
        })().finally(() => {
          setPendingInstallId((prev) => (prev === entry.instanceId ? null : prev));
        });
        return;
      }
      const result = await call<{ authorizationUrl?: string | null; interaction?: { type: string; requiresConsent?: boolean } | null }>(
        "providerAuth.start",
        { instanceId: entry.instanceId },
      );
      if (
        result?.authorizationUrl &&
        /^https?:\/\//i.test(result.authorizationUrl) &&
        !(result.interaction?.type === "browser" && result.interaction.requiresConsent)
      ) {
        setAuthUrl(result.authorizationUrl);
      }
      setDetail(entry.instanceId);
    });

  const cancelInstall = (entry: ServerProviderEntry, operationId: string) =>
    runGuarded(`cancel:${entry.instanceId}`, async () => {
      setRowErrors((prev) => {
        if (!(entry.instanceId in prev)) return prev;
        const next = { ...prev };
        delete next[entry.instanceId];
        return next;
      });
      try {
        await call("providerInstall.cancel", { instanceId: entry.instanceId, operationId });
        setStartedInstallIds((prev) => {
          if (!(entry.instanceId in prev)) return prev;
          const next = { ...prev };
          delete next[entry.instanceId];
          return next;
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        setRowErrors((prev) => ({ ...prev, [entry.instanceId]: message }));
        throw error;
      }
    });

  const refresh = () =>
    runGuarded("refresh", async () => {
      setRowErrors({});
      setStartedInstallIds({});
      setOpIdsByInstance({});
      setCheckError(null);
      try {
        await call("server.refreshProviders", {});
      } catch (error) {
        setCheckError(error instanceof Error ? error.message : String(error));
        throw error;
      }
    });

  const save = () =>
    runGuarded("save", async () => {
      if (!available || !selected || !selectedModel) throw new Error(tr("welcome.providers.selectionUnavailable"));
      // An unchanged default is sent as saved, so its options stay.
      const unchanged = savedHere !== null && savedModel?.slug === selectedModel.slug;
      const result = await setWelcomeDefault(client, unchanged ? savedHere : { instanceId: selected.instanceId, model: selectedModel.slug });
      if (!result.ok) throw new Error(result.error);
      onContinue();
    });

  if (detail !== null) {
    return (
      <section data-onboarding-surface="true" className="welcome-providers" aria-label={tr("welcome.providers.title")}>
        <button type="button" onClick={() => { setDetail(null); setAuthUrl(null); }}>{tr("welcome.providers.closeSetup")}</button>
        <div className="welcome-provider-detail">
          {authUrl ? <p><a className="welcome-provider-inline-link" href={authUrl} target="_blank" rel="noreferrer" onClick={openExternal(authUrl)}>{tr("welcome.providers.openSignIn")}</a></p> : null}
          {current ? <ProviderDetail entry={current} now={Date.now()} onKeptOff={() => {}} onRemoved={() => setDetail(null)} onDeleted={() => setDetail(null)} onSelect={setDetail} /> : <p role="status">{tr("welcome.providers.unknown")}</p>}
        </div>
      </section>
    );
  }

  const manualCmd = manual ? welcomeCliSignInCommand(manual, entries) : null;
  const globalError = act.error && !Object.values(rowErrors).includes(act.error) ? act.error : null;

  return (
    <section data-onboarding-surface="true" className="welcome-providers" aria-label={tr("welcome.providers.title")}>
      <p className="welcome-bubble">{tr("welcome.providers.intro")}</p>

      <div className="welcome-provider-toolbar">
        {act.busy === "refresh" ? (
          <span className="welcome-provider-summary" role="status">{tr("welcome.providers.checking")}</span>
        ) : feedFailed ? (
          <p className="welcome-provider-error-text" role="alert">
            {feed.status === "refused" ? tr("welcome.providers.refused", { reason: feed.refusal ?? "" }) : tr("welcome.providers.disconnected")}
          </p>
        ) : (
          <span className="welcome-provider-summary">
            {available
              ? tr("welcome.providers.detectedSummary", { installed: summary.installedCount, total: summary.primaryTotal })
              : tr("welcome.providers.checking")}
          </span>
        )}
        <button className="welcome-provider-recheck" style={{ flexShrink: 0 }} type="button" disabled={locked} aria-busy={act.busy === "refresh"} onClick={refresh}>
          <RefreshCwIcon className="welcome-provider-btn-icon" aria-hidden="true" /><span>{tr(feedFailed ? "providers.action.retry" : "welcome.providers.recheck")}</span>
        </button>
      </div>

      <ul className="welcome-provider-list">
        {rows.map(({ driver, entry }, index) => {
          const status = available ? (entry ? welcomeStatus(entry) : "unknown") : isChecking ? "checking" : "unknown";
          const label = entry ? title(entry) : NAMES[driver] ?? driver;
          const extra = index >= 3;
          const busy = entry ? providerState(entry).busy : null;
          const badge = welcomeDetectionBadge(entry, available);
          const installState = welcomeInstallState(entry);
          const installGuide = GUIDES[driver];
          const installCmd = !extra ? welcomeCliInstallCommand(driver) : null;
          const isStartingInstall = entry !== undefined && pendingInstallId === entry.instanceId;
          const isPostInstallVerifying =
            entry !== undefined &&
            !entry.probe.installed &&
            startedInstallIds[entry.instanceId] === true &&
            entry.install?.phase === "succeeded";
          const rowError = entry ? rowErrors[entry.instanceId] ?? null : null;
          const failedMessage = rowError ?? (installState.kind === "failed" ? installState.message : null);
          const isFailed = !busy && status === "install" && (installState.kind === "failed" || rowError !== null);
          const operationId =
            (installState.kind === "installing" ? installState.operationId : null) ||
            (entry ? opIdsByInstance[entry.instanceId] ?? "" : "");
          const cmdKey = entry?.instanceId ?? driver;
          const cmdCopyStatus = copiedCmd[cmdKey] ?? null;

          const statusWord = isStartingInstall
            ? tr("welcome.providers.installStarting")
            : isPostInstallVerifying
              ? tr("welcome.providers.installVerifying")
              : busy && entry
                ? providerState(entry).word
                : isFailed
                  ? tr("providers.install.failed", { name: label })
                  : status === "install" && entry?.setup?.canInstall
                    ? tr("providers.badge.oneClick")
                    : badge.kind === "not_installed" && status === "install"
                      ? null
                      : tr(`welcome.providers.${status}`);

          return (
            <li key={entry?.instanceId ?? driver + index} className="welcome-provider-row" data-welcome-provider-driver={driver}>
              <div className="welcome-provider-main">
                <Logo icon={entry ? iconOf(entry) : { driver }} tile={32} />
                <span className="welcome-provider-name">
                  <span className="welcome-provider-title-row">
                    <strong>{label}</strong>
                    {badge.kind === "installed" ? (
                      <span className="welcome-provider-badge" data-detection-badge="installed">
                        <CheckIcon className="welcome-provider-badge-icon" aria-hidden="true" />
                        <span>{tr("providers.badge.installed")}</span>
                        {badge.version ? <span className="welcome-provider-version">{`v${badge.version}`}</span> : null}
                      </span>
                    ) : badge.kind === "not_installed" ? (
                      <span className="welcome-provider-badge welcome-provider-badge-muted" data-detection-badge="not_installed">
                        {tr("providers.badge.notInstalled")}
                      </span>
                    ) : null}
                  </span>
                  {isChecking ? (
                    <span className="welcome-provider-status-checking">
                      <span
                        ref={observeVisibleAnimation}
                        className="welcome-provider-skeleton"
                        data-welcome-provider-skeleton=""
                        aria-hidden="true"
                      />
                      <span className="welcome-provider-status-text">{tr("welcome.providers.checking")}</span>
                    </span>
                  ) : statusWord ? (
                    <span className="welcome-provider-status-text">
                      {status === "connect" && !busy ? <i className="welcome-provider-signin-dot" aria-hidden="true" /> : null}
                      {statusWord}
                    </span>
                  ) : null}
                </span>

                <span className="welcome-provider-row-action">
                  {extra && entry ? (
                    <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>
                      {tr("welcome.providers.setupAction")}
                    </button>
                  ) : null}
                  {!extra && entry && !busy && status === "unknown" && (entry.probe.installed || entry.probe.status === "error") ? (
                    <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>
                      {tr("welcome.providers.setupAction")}
                    </button>
                  ) : null}
                  {!extra && entry && busy ? (
                    <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>
                      {tr("welcome.providers.setupAction")}
                    </button>
                  ) : null}
                  {!extra && entry && !busy && !isPostInstallVerifying && status === "install" && entry.setup?.canInstall ? (
                    <button
                      type="button"
                      className={isFailed ? undefined : "welcome-provider-primary-btn"}
                      disabled={act.busy !== null}
                      onClick={() => start(entry, "install")}
                    >
                      {tr(isFailed ? "providers.action.retry" : "welcome.providers.installAction")}
                    </button>
                  ) : null}
                  {!extra && !busy && status === "install" && !entry?.setup?.canInstall && installGuide ? (
                    <HintTooltip label={tr("welcome.providers.installGuide")} describe>
                      <a href={installGuide} target="_blank" rel="noreferrer" onClick={openExternal(installGuide)}>
                        {tr("welcome.providers.installAction")}
                      </a>
                    </HintTooltip>
                  ) : null}
                  {!extra && available && !entry && installGuide ? (
                    <a href={installGuide} target="_blank" rel="noreferrer" onClick={openExternal(installGuide)}>
                      {tr("welcome.providers.installGuide")}
                    </a>
                  ) : null}
                  {!extra && entry && !busy && status === "connect" && entry.setup?.canAuthenticate === true ? (
                    <button type="button" className="welcome-provider-primary-btn" disabled={act.busy !== null} onClick={() => start(entry, "connect")}>
                      {tr("welcome.providers.connectAction")}
                    </button>
                  ) : null}
                  {!extra && entry && !busy && status === "connect" && entry.setup?.canAuthenticate !== true ? (
                    <button type="button" onClick={() => { setDetail(null); setCopyState(null); setManual(driver); }}>
                      {tr("welcome.providers.connectAction")}
                    </button>
                  ) : null}
                </span>
              </div>

              {!extra && entry && installState.kind === "installing" ? (
                <div className="welcome-provider-subpanel welcome-provider-progress" data-welcome-install-progress={entry.instanceId}>
                  <div className="welcome-provider-progress-top">
                    <span className="welcome-provider-progress-label">{installPhaseLabel(tr, label, installState)}</span>
                    <button
                      type="button"
                      className="welcome-provider-compact-btn"
                      disabled={act.busy !== null || operationId.length === 0}
                      onClick={() => cancelInstall(entry, operationId)}
                    >
                      {tr("providers.action.cancel")}
                    </button>
                  </div>
                  <div
                    className="welcome-provider-progress-track"
                    role="progressbar"
                    aria-label={installPhaseLabel(tr, label, installState)}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={installState.percent ?? undefined}
                    aria-valuetext={installPhaseLabel(tr, label, installState)}
                  >
                    <div
                      ref={installState.percent === null ? observeVisibleAnimation : undefined}
                      className={
                        installState.percent === null
                          ? "welcome-provider-progress-fill welcome-provider-progress-indeterminate"
                          : "welcome-provider-progress-fill"
                      }
                      style={installState.percent === null ? undefined : { width: `${installState.percent}%` }}
                    />
                  </div>
                  {rowError ? <p className="welcome-provider-error-text" role="alert">{rowError}</p> : null}
                </div>
              ) : null}

              {!extra && entry && isFailed ? (
                <div className="welcome-provider-subpanel welcome-provider-error-box" role="alert" data-welcome-install-error={entry.instanceId}>
                  <p className="welcome-provider-error-text">{failedMessage ?? tr("providers.install.failed", { name: label })}</p>
                  {installCmd ? (
                    <div className="welcome-provider-cmd-row">
                      <code className="welcome-provider-code">{installCmd}</code>
                      <button
                        type="button"
                        className="welcome-provider-compact-btn"
                        onClick={() => copyCommandText(cmdKey, installCmd)}
                      >
                        {cmdCopyStatus === "copied" ? (
                          <CheckIcon className="welcome-provider-btn-icon" aria-hidden="true" />
                        ) : (
                          <CopyIcon className="welcome-provider-btn-icon" aria-hidden="true" />
                        )}<span>{tr(cmdCopyStatus === "copied" ? "providers.action.copied" : "welcome.providers.copyCommand")}</span>
                      </button>
                    </div>
                  ) : null}
                  {cmdCopyStatus === "failed" ? <span className="welcome-provider-error-text" role="alert">{tr("botHome.copyFailed")}</span> : null}
                  {installGuide ? (
                    <a className="welcome-provider-inline-link" href={installGuide} target="_blank" rel="noreferrer" onClick={openExternal(installGuide)}>
                      {tr("welcome.providers.openGuide")}
                    </a>
                  ) : null}
                </div>
              ) : null}

              {!extra && entry && !busy && !isFailed && !isPostInstallVerifying && status === "install" && !entry.setup?.canInstall && installCmd ? (
                <div className="welcome-provider-subpanel welcome-provider-fallback-box" data-welcome-install-fallback={entry.instanceId}>
                  <span className="welcome-provider-fallback-hint">{tr("welcome.providers.manualInstallHint")}</span>
                  <div className="welcome-provider-cmd-row">
                    <code className="welcome-provider-code">{installCmd}</code>
                    <button
                      type="button"
                      className="welcome-provider-compact-btn"
                      onClick={() => copyCommandText(cmdKey, installCmd)}
                    >
                      {cmdCopyStatus === "copied" ? (
                        <CheckIcon className="welcome-provider-btn-icon" aria-hidden="true" />
                      ) : (
                        <CopyIcon className="welcome-provider-btn-icon" aria-hidden="true" />
                      )}<span>{tr(cmdCopyStatus === "copied" ? "providers.action.copied" : "welcome.providers.copyCommand")}</span>
                    </button>
                  </div>
                  {cmdCopyStatus === "failed" ? <span className="welcome-provider-error-text" role="alert">{tr("botHome.copyFailed")}</span> : null}
                </div>
              ) : null}
            </li>
          );
        })}
      </ul>

      {manual ? (
        <div className="welcome-provider-manual" role="status">
          {manual === "codex" ? tr("welcome.providers.manualCodex") : manual === "claudeAgent" ? tr("welcome.providers.manualClaude") : <>{tr("welcome.providers.manualGuide")} <a className="welcome-provider-inline-link" href={GUIDES[manual]} target="_blank" rel="noreferrer" onClick={GUIDES[manual] ? openExternal(GUIDES[manual]) : undefined}>{tr("welcome.providers.openGuide")}</a></>}
          {manualCmd ? (
            <button
              type="button"
              onClick={() => {
                void (async () => {
                  try {
                    await navigator.clipboard.writeText(manualCmd);
                    setCopyState("copied");
                  } catch {
                    setCopyState("failed");
                  }
                })();
              }}
            >
              {tr(copyState === "copied" ? "providers.action.copied" : "botHome.copy")}
            </button>
          ) : null}
          {copyState === "failed" ? <span className="welcome-provider-error-text" role="alert">{tr("botHome.copyFailed")}</span> : null}
        </div>
      ) : null}

      {available && readyWithModels.length === 0 ? (
        <p className="welcome-provider-skip-note" data-welcome-providers-skip-note="">{tr("welcome.providers.zeroConnectedHint")}</p>
      ) : null}

      {canChooseDefault ? (
        <fieldset className="welcome-provider-default" disabled={act.busy !== null}>
          <legend>{tr("welcome.providers.defaultTitle")}</legend>
          <label>
            {tr("welcome.providers.providerLabel")}{" "}
            <select value={selected?.instanceId ?? ""} onChange={(e) => { setChoice(e.target.value); setModel(null); }}>
              {selected ? null : <option value="" disabled>{tr("welcome.providers.choose")}</option>}
              {readyWithModels.map((e) => <option key={e.instanceId} value={e.instanceId}>{title(e)}</option>)}
            </select>
          </label>
          {selected ? (
            <label>
              {tr("welcome.providers.modelLabel")}{" "}
              {/* Picking a model also keeps the provider it belongs to, whatever the host answers later. */}
              <select value={selectedModel?.slug ?? ""} onChange={(e) => { setChoice(selected.instanceId); setModel(e.target.value); }}>
                {selectedModel ? null : <option value="" disabled>{tr("welcome.providers.choose")}</option>}
                {selected.probe.models.map((m) => <option key={m.slug} value={m.slug}>{m.name || m.slug}</option>)}
              </select>
            </label>
          ) : null}
        </fieldset>
      ) : null}

      {globalError ? <p className="welcome-provider-alert" role="alert">{globalError}</p> : null}

      <div className="welcome-provider-actions">
        {onBack ? <button type="button" onClick={onBack} disabled={locked}>{tr("onboarding.action.back")}</button> : null}
        <button type="button" onClick={onContinue} disabled={locked}>{tr("welcome.providers.skip")}</button>
        {canChooseDefault ? <button type="button" onClick={save} disabled={!selectedModel || act.busy !== null}>{tr("welcome.providers.continue")}</button> : null}
      </div>
    </section>
  );
}
