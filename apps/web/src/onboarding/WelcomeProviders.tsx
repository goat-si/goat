import "../i18n/groups/providers.ts";
import { useRef, useState, useSyncExternalStore } from "react";
import { useClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT } from "../i18n/index.ts";
import { useAction, useProviderCall, useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import { findCatalogModel, type Selection } from "../providers/defaultSelection.ts";
import { ProviderDetail } from "../providers/ProviderDetail.tsx";
import { enableBody, title } from "../providers/view.ts";
import type { ProviderInstallState, ServerProviderEntry } from "../providers/wire.ts";
import { RefreshCwIcon } from "../components/solar/index.tsx";
import "./welcomeProviders.css";
import { isWelcomeReady, welcomeProgressSummary, welcomeRows, welcomeSetupStep } from "./welcomeProviders.logic.ts";
import { openExternal, WelcomeProviderRow } from "./WelcomeProviderRow.tsx";
import { readWelcomeSettings, setWelcomeDefault } from "./welcomeSettings.ts";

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
  const [authUrl, setAuthUrl] = useState<string | null>(null);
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
  const readyWithModels = (entries ?? []).filter(isWelcomeReady);
  const canChooseDefault = available && readyWithModels.length > 0;
  // Preselect what the person already saved, or the first ready provider when nothing is saved, one with a confirmed sign-in
  // first. An unknown or unready saved default preselects nothing: one click on the primary button must never replace it unseen.
  const firstReady = readyWithModels.find((e) => welcomeSetupStep(e) === "ready") ?? readyWithModels[0];
  const presetId = saved === null ? null : saved.selection ? saved.selection.instanceId : firstReady?.instanceId ?? null;
  const selected = readyWithModels.find((e) => e.instanceId === (choice ?? presetId));
  const savedHere = saved?.selection && saved.selection.instanceId === selected?.instanceId ? saved.selection : null;
  const savedModel = savedHere ? findCatalogModel(selected?.probe.models, savedHere.model) : undefined;
  const providerDefault = selected?.probe.models.find((m) => m.isDefault) ?? selected?.probe.models[0];
  const selectedModel =
    model !== null ? selected?.probe.models.find((m) => m.slug === model) : saved === null ? undefined : savedHere ? savedModel : providerDefault;
  // Leaving is possible while a check runs (and its button keeps the focus); only an action that changes something holds the step.
  const locked = act.busy !== null && act.busy !== "refresh" && !act.busy.startsWith("recheck:");

  const runGuarded = (key: string, fn: () => Promise<void>) => {
    if (inFlightRef.current !== null) return;
    inFlightRef.current = key;
    void act.run(key, fn).finally(() => {
      if (inFlightRef.current === key) inFlightRef.current = null;
    });
  };

  const clearRowError = (id: string) =>
    setRowErrors((prev) => {
      if (!(id in prev)) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
  /** Runs a row's action; what goes wrong is said in that row. */
  const runInRow = (key: string, id: string, fn: () => Promise<unknown>) =>
    runGuarded(`${key}:${id}`, async () => {
      clearRowError(id);
      try {
        await fn();
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        setRowErrors((prev) => ({ ...prev, [id]: message }));
        throw error;
      }
    });
  const openDetail = (entry: ServerProviderEntry) => {
    setAuthUrl(null);
    setDetail(entry.instanceId);
  };
  const turnOn = (entry: ServerProviderEntry) =>
    runInRow("turn-on", entry.instanceId, () => call("goat2.setProviderInstance", enableBody(entry)));
  const recheck = (driver: string, entry: ServerProviderEntry | undefined) =>
    runInRow("recheck", entry?.instanceId ?? driver, () => call("server.refreshProviders", entry ? { instanceId: entry.instanceId } : {}));

  const install = (entry: ServerProviderEntry) =>
    runInRow("install", entry.instanceId, async () => {
      const id = entry.instanceId;
      setPendingInstallId(id);
      setOpIdsByInstance((prev) => ({ ...prev, [id]: "" }));
      await call<ProviderInstallState | undefined>("providerInstall.start", { instanceId: id })
        .then((result) => {
          setStartedInstallIds((prev) => ({ ...prev, [id]: true }));
          setOpIdsByInstance((prev) => ({ ...prev, [id]: result?.operationId ?? "" }));
        })
        .finally(() => setPendingInstallId((prev) => (prev === id ? null : prev)));
    });

  const signIn = (entry: ServerProviderEntry) =>
    runInRow("connect", entry.instanceId, async () => {
      setAuthUrl(null);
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
    runInRow("cancel", entry.instanceId, async () => {
      await call("providerInstall.cancel", { instanceId: entry.instanceId, operationId });
      setStartedInstallIds((prev) => {
        if (!(entry.instanceId in prev)) return prev;
        const next = { ...prev };
        delete next[entry.instanceId];
        return next;
      });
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
          const id = entry?.instanceId ?? driver;
          return (
            <WelcomeProviderRow
              key={entry?.instanceId ?? driver + index}
              driver={driver}
              entry={entry}
              named={index < 3}
              available={available}
              loading={isChecking}
              busy={act.busy !== null}
              startingInstall={pendingInstallId === id}
              verifyingInstall={entry !== undefined && !entry.probe.installed && startedInstallIds[id] === true && entry.install?.phase === "succeeded"}
              startedOperationId={opIdsByInstance[id] ?? ""}
              error={rowErrors[id] ?? null}
              onInstall={install}
              onCancelInstall={cancelInstall}
              onSignIn={signIn}
              onTurnOn={turnOn}
              onRecheck={(e) => recheck(driver, e)}
              onOpen={openDetail}
            />
          );
        })}
      </ul>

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

      {globalError ? <p className="welcome-provider-alert" role="alert"><HostErrorText message={globalError} /></p> : null}

      <div className="welcome-provider-actions">
        {onBack ? <button type="button" onClick={onBack} disabled={locked}>{tr("onboarding.action.back")}</button> : null}
        <button type="button" onClick={onContinue} disabled={locked}>{tr("welcome.providers.skip")}</button>
        {canChooseDefault ? <button type="button" onClick={save} disabled={!selectedModel || act.busy !== null}>{tr("welcome.providers.continue")}</button> : null}
      </div>
    </section>
  );
}
