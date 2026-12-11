import { useState, type MouseEvent } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { useAction, useProviderCall, useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import { ProviderDetail } from "../providers/ProviderDetail.tsx";
import { iconOf, providerState, title } from "../providers/view.ts";
import { Logo } from "../providers/ui.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { openSafeExternalUrl } from "../settings/AccountSignInSheet.tsx";
import { hasDesktopOpener } from "../auth/signInTab.ts";
import "./welcomeProviders.css";
import { welcomeRows, welcomeStatus } from "./welcomeProviders.logic.ts";
import { setWelcomeDefault } from "./welcomeSettings.ts";
import { HintTooltip } from "../HintTooltip.tsx";

const names: Record<string, string> = { claudeAgent: "Claude", codex: "Codex", antigravity: "Antigravity" };
const guides: Record<string, string> = { claudeAgent: "https://code.claude.com/docs/en/setup", codex: "https://developers.openai.com/codex/quickstart/", antigravity: "https://antigravity.google/docs/getting-started?tab=cli" };

function extractManualCommand(driver: string, entries: readonly ServerProviderEntry[] | null): string | null {
  if (driver === "codex") return "codex login";
  if (driver === "claudeAgent") {
    const msg = entries?.find((e) => e.driver === "claudeAgent")?.probe.message ?? "";
    const match = /`([^`]*claude auth login[^`]*)`/.exec(msg);
    return match?.[1] ?? "claude auth login";
  }
  return null;
}

export function WelcomeProviders({ onContinue, onBack }: { readonly onContinue: () => void; readonly onBack?: (() => void) | undefined }) {
  const tr = useWebT();
  const client = useClient();
  const entries = useProviderEntries();
  const feed = useProviderFeed();
  const call = useProviderCall();
  const act = useAction();
  const [detail, setDetail] = useState<string | null>(null);
  const [manual, setManual] = useState<string | null>(null);
  const [authUrl, setAuthUrl] = useState<string | null>(null);
  const [copyState, setCopyState] = useState<"copied" | "failed" | null>(null);
  const [choice, setChoice] = useState("");
  const [model, setModel] = useState("");
  const current = entries?.find(e => e.instanceId === detail);
  const available = feed?.status === "live";
  const rows = welcomeRows(available ? entries ?? [] : []);
  const connectedWithModels = (entries ?? []).filter(e => e.enabled && welcomeStatus(e) === "connected" && e.probe.models.length > 0);
  const selected = entries?.find(e => e.instanceId === choice);
  const openExternal = (url: string) => (event: MouseEvent<HTMLAnchorElement>) => {
    if (!hasDesktopOpener()) return;
    event.preventDefault();
    openSafeExternalUrl(url);
  };
  const start = (entry: ServerProviderEntry, action: "install" | "connect") => void act.run(action, async () => {
    setManual(null); setAuthUrl(null);
    if (action === "install") {
      await call("providerInstall.start", { instanceId: entry.instanceId });
    } else {
      const result = await call<{ authorizationUrl?: string | null; interaction?: { type: string; requiresConsent?: boolean } | null }>("providerAuth.start", { instanceId: entry.instanceId });
      if (result?.authorizationUrl && /^https?:\/\//i.test(result.authorizationUrl) && !(result.interaction?.type === "browser" && result.interaction.requiresConsent)) setAuthUrl(result.authorizationUrl);
    }
    setDetail(entry.instanceId);
  });
  const save = () => void act.run("save", async () => {
    if (!available || !selected?.enabled || welcomeStatus(selected) !== "connected" || !selected.probe.models.some(m => m.slug === model)) throw new Error(tr("welcome.providers.selectionUnavailable"));
    const result = await setWelcomeDefault(client, { instanceId: selected.instanceId, model });
    if (!result.ok) throw new Error(result.error);
    onContinue();
  });
  if (detail !== null) return <section data-onboarding-surface="true" className="welcome-providers" aria-label={tr("welcome.providers.title")}>
    <button type="button" onClick={() => { setDetail(null); setAuthUrl(null); }}>{tr("welcome.providers.closeSetup")}</button>
    <div className="welcome-provider-detail">
      {authUrl ? <p><a href={authUrl} target="_blank" rel="noreferrer" onClick={openExternal(authUrl)}>{tr("welcome.providers.openSignIn")}</a></p> : null}
      {current ? <ProviderDetail entry={current} now={Date.now()} onKeptOff={() => {}} onRemoved={() => setDetail(null)} onDeleted={() => setDetail(null)} onSelect={setDetail} /> : <p role="status">{tr("welcome.providers.unknown")}</p>}
    </div>
  </section>;
  const manualCmd = manual ? extractManualCommand(manual, entries) : null;
  return <section data-onboarding-surface="true" className="welcome-providers" aria-label={tr("welcome.providers.title")}>
    <p className="welcome-bubble">{tr("welcome.providers.intro")}</p>
    {feed?.status === "refused" ? <p role="alert">{tr("welcome.providers.refused", { reason: feed.refusal ?? "" })}</p> : null}
    {feed?.status === "disconnected" || feed?.status === "disposed" ? <p role="alert">{tr("welcome.providers.disconnected")}</p> : null}
    <ul className="welcome-provider-list">
      {rows.map(({ driver, entry }, index) => {
        const status = available ? (entry ? welcomeStatus(entry) : "unknown") : "checking";
        const label = entry ? title(entry) : names[driver] ?? driver;
        const extra = index >= 3;
        const busy = entry ? providerState(entry).busy : null;
        const installGuide = guides[driver];
        return <li key={entry?.instanceId ?? driver + index} className="welcome-provider-row">
          <Logo icon={entry ? iconOf(entry) : { driver }} tile={32} />
          <span className="welcome-provider-name"><strong>{label}</strong><span>{status === "connect" && !busy ? <i className="welcome-provider-signin-dot" aria-hidden="true" /> : null}{busy && entry ? providerState(entry).word : tr(`welcome.providers.${status}`)}</span></span>
          {extra && entry ? <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>{tr("welcome.providers.setupAction")}</button> : null}
          {!extra && entry && !busy && status === "unknown" && (entry.probe.installed || entry.probe.status === "error") ? <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>{tr("welcome.providers.setupAction")}</button> : null}
          {!extra && entry && busy ? <button type="button" onClick={() => { setAuthUrl(null); setManual(null); setDetail(entry.instanceId); }}>{tr("welcome.providers.setupAction")}</button> : null}
          {!extra && entry && !busy && status === "install" && entry.setup?.canInstall ? <button type="button" disabled={act.busy !== null} onClick={() => start(entry, "install")}>{tr("welcome.providers.installAction")}</button> : null}
          {!extra && !busy && status === "install" && !entry?.setup?.canInstall && installGuide ? <HintTooltip label={tr("welcome.providers.installGuide")} describe><a href={installGuide} target="_blank" rel="noreferrer" onClick={openExternal(installGuide)}>{tr("welcome.providers.installAction")}</a></HintTooltip> : null}
          {!extra && available && !entry && installGuide ? <a href={installGuide} target="_blank" rel="noreferrer" onClick={openExternal(installGuide)}>{tr("welcome.providers.installGuide")}</a> : null}
          {!extra && entry && !busy && status === "connect" && entry.setup?.canAuthenticate === true ? <button type="button" disabled={act.busy !== null} onClick={() => start(entry, "connect")}>{tr("welcome.providers.connectAction")}</button> : null}
          {!extra && entry && !busy && status === "connect" && entry.setup?.canAuthenticate !== true ? <button type="button" onClick={() => { setDetail(null); setCopyState(null); setManual(driver); }}>{tr("welcome.providers.connectAction")}</button> : null}
        </li>;
      })}
    </ul>
    {manual ? <div className="welcome-provider-manual" role="status">{manual === "codex" ? tr("welcome.providers.manualCodex") : manual === "claudeAgent" ? tr("welcome.providers.manualClaude") : <>{tr("welcome.providers.manualGuide")} <a href={guides[manual]} target="_blank" rel="noreferrer" onClick={guides[manual] ? openExternal(guides[manual]) : undefined}>{tr("welcome.providers.openGuide")}</a></>}{manualCmd ? <button type="button" onClick={() => { void (async () => { try { await navigator.clipboard.writeText(manualCmd); setCopyState("copied"); } catch { setCopyState("failed"); } })(); }}>{tr(copyState === "copied" ? "providers.action.copied" : "botHome.copy")}</button> : null}{copyState === "failed" ? <span role="alert">{tr("botHome.copyFailed")}</span> : null}</div> : null}
    <button className="welcome-provider-recheck" type="button" disabled={!available || act.busy !== null} onClick={() => void act.run("refresh", () => call("server.refreshProviders", {}))}>{tr("welcome.providers.recheck")}</button>
    {available && connectedWithModels.length === 0 ? (
      <p className="welcome-provider-skip-note" data-welcome-providers-skip-note="">{tr("welcome.providers.zeroConnectedHint")}</p>
    ) : null}
    <fieldset className="welcome-provider-default" disabled={!available || act.busy !== null}>
      <legend>{tr("welcome.providers.defaultTitle")}</legend>
      <label>{tr("welcome.providers.providerLabel")} <select value={choice} onChange={e => { setChoice(e.target.value); setModel(""); }}>
        <option value="">{tr("welcome.providers.choose")}</option>
        {connectedWithModels.map(e => <option key={e.instanceId} value={e.instanceId}>{title(e)}</option>)}
      </select></label>
      {selected ? <label>{tr("welcome.providers.modelLabel")} <select value={model} onChange={e => setModel(e.target.value)}><option value="">{tr("welcome.providers.choose")}</option>{selected.probe.models.map(m => <option key={m.slug} value={m.slug}>{m.slug}</option>)}</select></label> : null}
    </fieldset>
    {act.error ? <p role="alert">{act.error}</p> : null}
    <div className="welcome-provider-actions">
      {onBack ? <button type="button" onClick={onBack} disabled={act.busy !== null}>{tr("onboarding.action.back")}</button> : null}
      <button type="button" onClick={onContinue} disabled={act.busy !== null}>{tr("welcome.providers.skip")}</button>
      <button type="button" onClick={save} disabled={!available || !choice || !model || act.busy !== null}>{tr("welcome.providers.continue")}</button>
    </div>
  </section>;
}
