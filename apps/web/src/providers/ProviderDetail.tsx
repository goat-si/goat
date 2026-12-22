// One provider, as plain sections (boards 1PBB-2 list+detail, 1Q0P-2 sign-in, 2LET-2 cloud opt-in, 2LEU-2 repair /
// install / another account). Every action is a provider command on the approved wire (docs/part2/provider-wire.md);
// what the wire cannot do yet is not offered.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { confirmDialog, projectSettingsToast } from "../surfaces.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { useAction, useProviderCall, useProviderEntries } from "./context.tsx";
import { CLOUD, DRIVERS } from "./catalogMeta.ts";
import { SEPARATE_ACCOUNT_DRIVERS, routedVia, headerLine, isNonReinstallableFailure, isProbeChecking, maskEmail, nextInstanceId, providerState, readyNote, title, titleParts, iconOf, warningNote } from "./view.ts";
import { Button, Chevron, DotMark, ErrorLine, FAINT, INK, LinkButton, Logo, MUTED, Plus, Row, Section, Toggle, text } from "./ui.tsx";
import { CodeModeSection } from "./CodeModeSection.tsx";
import { CodexHooksSection } from "./CodexHooksSection.tsx";
import { GrokAuthSection } from "./GrokAuthSection.tsx";
import { ANTIGRAVITY_AUTH_MODES, AntigravityDetailsFields, AntigravityLoginNote } from "./AntigravityAuthSection.tsx";
import { useSignInAfterInstall } from "./signInAfterInstall.ts";
import { SignInTranscript, TerminalLineInput } from "./SignInTerminal.tsx";
import {
  CredentialsForm,
  FailedAuthAlternatives,
  ManualCallbackPasteBox,
  RemoteAuthStatusCard,
  flowAcceptsCallback,
  flowSignInUrl,
  formatAuthClockTime,
  openProviderAuthUrl,
} from "./ProviderRemoteAuthPanel.tsx";
import { useWebLocale, useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import { ProtectedSecretValue } from "../components/ProtectedSecretValue.tsx";
import { markProviderSignInStarted, useProviderSignInReconcile } from "./providerSignInReconcile.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";

const INSTALLING = new Set(["downloading", "extracting", "verifying"]);

export interface DetailProps {
  entry: ServerProviderEntry;
  now: number;
  /** Turned off from here: stays in the list (ui-state); turned on or removed: leaves that list. */
  onKeptOff: (instanceId: string, kept: boolean) => void;
  /** Removed from the list: switched off and hidden here until it is added again (built-in defaults). */
  onRemoved: (instanceId: string) => void;
  /** Deleted on the host: clears local keptOff/hidden markers without adding to hidden. */
  onDeleted?: (instanceId: string) => void;
  onSelect: (instanceId: string) => void;
}

const wireInstance = (e: ServerProviderEntry, patch: Partial<{ enabled: boolean; displayName: string | null }>) => {
  const displayName = patch.displayName === undefined ? e.displayName : patch.displayName ?? undefined;
  return {
    instanceId: e.instanceId, driver: e.driver, enabled: patch.enabled ?? e.enabled,
    ...(displayName ? { displayName } : {}), ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}),
  };
};

export function ProviderDetail({ entry: e, now, onKeptOff, onRemoved, onDeleted, onSelect }: DetailProps) {
  const tr = useWebT();
  const locale = useWebLocale();
  const scopeCtx = useSettingsMachineScope();
  const runsOnLabel =
    scopeCtx?.scope.kind === "environment" && !scopeCtx.scope.isLocal
      ? scopeCtx.scope.label
      : tr("providers.detail.thisMac");
  const call = useProviderCall();
  const entries = useProviderEntries() ?? [];
  const act = useAction();
  const state = providerState(e);
  const t = titleParts(e);
  const [details, setDetails] = useState(false);
  // Details and the error belong to one instance: switching instanceId resets them during render.
  const [detailsInstanceId, setDetailsInstanceId] = useState(e.instanceId);
  if (detailsInstanceId !== e.instanceId) { setDetailsInstanceId(e.instanceId); setDetails(false); act.setError(null); }

  const isDeletable = e.driver === "acpRegistry" || e.instanceId !== e.driver;
  const deleting = act.busy === "delete";
  const removing = act.busy === "delete" || act.busy === "remove";
  const checking = act.busy === "refresh";
  const setEnabled = (on: boolean) => act.run("toggle", async () => {
    await call("goat2.setProviderInstance", wireInstance(e, { enabled: on }));
    onKeptOff(e.instanceId, !on);
  });
  const remove = () => act.run("remove", async () => {
    if (e.enabled) await call("goat2.setProviderInstance", wireInstance(e, { enabled: false }));
    onRemoved(e.instanceId);
  });
  const deleteInstance = () => act.run("delete", async () => {
    const confirmed = await confirmDialog(
      tr(e.driver === "acpRegistry" ? "providers.detail.deleteConfirmAgent" : "providers.detail.deleteConfirmAccount", { name: title(e) }),
      { variant: "destructive", initialFocus: "cancel" },
    );
    if (!confirmed) return;
    await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId: e.instanceId });
    // GOAT 1 (ProviderSettingsPanel.tsx deleteInstance): a registry agent's downloaded binary goes with its entry; the
    // host keeps it while another agent still uses it. The entry is gone either way, so a failure only warns.
    if (e.driver === "acpRegistry" && e.acpAgentId && !e.config?.includes("commandPath")) {
      await call("server.uninstallAcpRegistryManagedBinary", { agentId: e.acpAgentId }).catch((error: unknown) => {
        projectSettingsToast("warning", tr("providers.detail.binaryLeft"), error instanceof Error ? error.message : undefined);
      });
    }
    if (onDeleted) onDeleted(e.instanceId);
    else onKeptOff(e.instanceId, false);
  });
  const refresh = () => act.run("refresh", async () => { await call("server.refreshProviders", { instanceId: e.instanceId }); });
  const addAccount = () => act.run("account", async () => {
    const instanceId = nextInstanceId(entries, e.driver);
    const n = entries.filter((x) => x.driver === e.driver).length + 1;
    await call("goat2.setProviderInstance", { instanceId, driver: e.driver, enabled: true, displayName: tr("providers.detail.accountN", { count: n }) });
    onKeptOff(instanceId, false);
    onSelect(instanceId);
  });
  const { signInAfterInstall, markStarted } = useSignInAfterInstall(e);
  const driverCloud = DRIVERS[e.driver]?.cloud;
  const install = () => act.run("install", async () => { markStarted(); await call("providerInstall.start", { instanceId: e.instanceId }); });
  const cancelInstall = () => act.run("install-cancel", () => call("providerInstall.cancel", { instanceId: e.instanceId, operationId: e.install?.operationId ?? "" }));

  return (
    <div data-provider-detail={e.instanceId} data-settings-ld-pad="" style={{ display: "flex", flexDirection: "column", maxWidth: 720, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 12, paddingBottom: 6 }}>
        <Logo icon={iconOf(e)} tile={36} />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h1 tabIndex={-1} style={{ margin: 0, ...text(18, INK, 600) }}>{t.name}{t.account ? <span style={{ color: FAINT }}> · {t.account}</span> : null}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <DotMark dot={state.dot} />
            <span data-provider-state="" style={text(12, MUTED)}>{headerLine(e, now, locale)}</span>
          </div>
        </div>
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
          <span style={text(12, MUTED)}>{e.enabled ? tr("providers.detail.on") : tr("providers.state.off")}</span>
          <Toggle on={e.enabled} label={tr("providers.detail.toggleAria", { name: t.name })} disabled={act.busy === "toggle" || removing} onChange={(on) => void setEnabled(on)} />
          <Button actionId="check" disabled={act.busy !== null} onClick={() => void refresh()}>
            <RefreshIcon />
            {checking ? tr("providers.action.checking") : tr("providers.action.check")}
          </Button>
          {isDeletable ? (
            <Button danger actionId="delete" disabled={act.busy !== null} onClick={() => void deleteInstance()}>
              <TrashIcon />
              {deleting ? tr("providers.action.deleting") : e.driver === "acpRegistry" ? tr("providers.detail.deleteAgent") : tr("providers.detail.deleteAccount")}
            </Button>
          ) : (
            <Button danger actionId="remove" disabled={act.busy !== null} onClick={() => void remove()}>
              <TrashIcon />
              {act.busy === "remove" ? tr("providers.action.removing") : tr("providers.action.remove")}
            </Button>
          )}
        </div>
      </div>
      <ErrorLine error={act.error} />
      <Banner e={e} />
      {readyNote(e) ? <div data-provider-note="" style={{ marginTop: 10, ...text(13, MUTED) }}>{readyNote(e)}</div> : null}
      {warningNote(e) ? <div data-provider-warning-note="" role="status" style={{ marginTop: 10, ...text(13, MUTED) }}>{warningNote(e)}</div> : null}
      {state.need === "repair" && !state.busy ? <RepairCard e={e} onReinstall={e.setup?.canInstall ? install : null} busy={act.busy === "install"} /> : null}
      {state.need === "install" && !state.busy && e.enabled ? <InstallCard e={e} onInstall={e.setup?.canInstall ? install : null} busy={act.busy === "install"} /> : null}
      {e.install && (INSTALLING.has(e.install.phase) || e.install.phase === "failed") ? <InstallProgress e={e} onCancel={cancelInstall} onRetry={install} /> : null}
      <AccountSection e={e} onAddAccount={e.driver === "acpRegistry" ? null : addAccount} autoSignIn={signInAfterInstall} />
      <UsageSection e={e} now={now} />
      <ModelsSection key={e.instanceId} e={e} />
      <CodeModeSection e={e} />
      <CodexHooksSection key={`hooks:${e.instanceId}`} e={e} />
      <Section title={tr("providers.detail.runsOn")}>
        <Row label={runsOnLabel}>
          <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <DotMark dot={state.dot === "green" ? "green" : e.probe.installed ? "green" : "grey"} />
            <span>{state.dot === "green" ? tr("providers.detail.online") : e.probe.installed ? (e.probe.version ? tr("providers.detail.installedVersion", { version: e.probe.version }) : tr("providers.badge.installed")) : tr("providers.badge.notInstalled")}</span>
          </span>
        </Row>
      </Section>
      {driverCloud ? <CloudSection cloud={driverCloud} /> : null}
      <DetailsRow e={e} open={details} onToggle={() => setDetails((d) => !d)} />
    </div>
  );
}

function RefreshIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M21 12a9 9 0 1 1-2.64-6.36M21 3v6h-6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function TrashIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v5M14 11v5" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Board 1Q0P-2: one blue line saying why sign-in matters. */
function Banner({ e }: { e: ServerProviderEntry }) {
  const tr = useWebT();
  const s = providerState(e);
  if (s.need !== "sign-in" || !e.enabled) return null;
  // A host message that sends the user to provider settings (v1 ACP probes: 'Sign in in provider settings using "…"')
  // is shown here, on that page, above the Sign in button: it adds nothing, so the board's sentence stands instead.
  const hostWhy = e.probe.message && e.probe.message !== "Not signed in" && !/provider settings/i.test(e.probe.message) ? e.probe.message : null;
  const why = e.probe.auth.action?.message ?? hostWhy
    ?? tr("providers.banner.signInWhy", { name: titleParts(e).name });
  return (
    <div style={{ alignItems: "center", backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)", borderRadius: 10, display: "flex", gap: 10, marginTop: 10, paddingBlock: 12, paddingInline: 14 }}>
      <DotMark dot="blue" />
      <span style={text(13)}>{why}</span>
    </div>
  );
}

/** Board 2LEU-2: the provider cannot start. */
function RepairCard({ e, onReinstall, busy }: { e: ServerProviderEntry; onReinstall: (() => void) | null; busy: boolean }) {
  const tr = useWebT();
  const [open, setOpen] = useState(false);
  const name = titleParts(e).name;
  const skipReinstall = isNonReinstallableFailure(e.probe.message);
  return (
    <div role="group" aria-label={tr("providers.state.needsRepair")} style={{ borderRadius: 10, boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{e.probe.message ? tr("providers.repair.cantStartReason", { name, reason: lower(e.probe.message) }) : tr("providers.repair.cantStart", { name })}</div>
      {skipReinstall ? null : (
        <>
          <div style={text(13, MUTED)}>{onReinstall ? tr("providers.repair.reinstallNote") : tr("providers.repair.reinstallManual", { name })}</div>
          {onReinstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onReinstall} disabled={busy}>{tr("providers.action.reinstall")}</Button></div> : null}
        </>
      )}
      {e.probe.message ? (
        <>
          <LinkButton onClick={() => setOpen((o) => !o)} expanded={open}><Chevron open={open} /><span style={text(12, MUTED, 500)}>{tr("providers.repair.showFailure")}</span></LinkButton>
          {open ? <pre style={{ margin: 0, whiteSpace: "pre-wrap", ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace" }}>{e.probe.message}</pre> : null}
        </>
      ) : null}
    </div>
  );
}

const lower = (s: string) => { const t = s.replace(/\.$/, ""); return t.charAt(0).toLowerCase() + t.slice(1) + "."; };

function InstallCard({ e, onInstall, busy }: { e: ServerProviderEntry; onInstall: (() => void) | null; busy: boolean }) {
  const tr = useWebT();
  const name = titleParts(e).name;
  return (
    <div role="group" aria-label={tr("providers.badge.notInstalled")} style={{ borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{tr("providers.install.notInstalled", { name })}</div>
      <div style={text(13, MUTED)}>{onInstall ? tr("providers.install.auto", { name }) : tr("providers.install.manual", { name })}</div>
      {onInstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onInstall} disabled={busy}>{tr("providers.action.install")}</Button></div> : null}
    </div>
  );
}

function InstallProgress({ e, onCancel, onRetry }: { e: ServerProviderEntry; onCancel: () => void; onRetry: () => void }) {
  const tr = useWebT();
  const i = e.install; if (!i) return null;
  const name = titleParts(e).name;
  const pct = i.totalBytes ? Math.min(100, Math.round((i.downloadedBytes / i.totalBytes) * 100)) : null;
  // Shown while downloading, extracting or verifying (failed shows its message instead).
  const step: readonly [WebTranslationKey, WebTranslationKey] = i.phase === "downloading" ? ["providers.install.downloading", "providers.install.downloadingPercent"]
    : i.phase === "extracting" ? ["providers.install.unpacking", "providers.install.unpackingPercent"] : ["providers.install.verifying", "providers.install.verifyingPercent"];
  const target = name + (i.version ? " " + i.version : "");
  const reinstall = e.probe.installed;
  return (
    <Section title={i.phase === "failed" ? tr("providers.action.install") : reinstall ? tr("providers.install.reinstalling") : tr("providers.state.installing")}>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <div style={text(13)}>{i.phase === "failed" ? (i.message ?? tr("providers.install.failed", { name })) : pct === null ? tr(step[0], { name: target }) : tr(step[1], { name: target, percent: pct })}</div>
        {i.phase !== "failed" ? (
          <div role="progressbar" aria-valuenow={pct ?? undefined} aria-valuemin={0} aria-valuemax={100} style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4 }}>
            <div style={{ backgroundColor: INK, borderRadius: 99, height: 4, width: `${pct ?? 0}%` }} />
          </div>
        ) : null}
        <div style={{ display: "flex" }}>{i.phase === "failed" ? <Button onClick={onRetry}>{tr("providers.action.retry")}</Button> : <Button onClick={onCancel}>{tr("providers.action.cancel")}</Button>}</div>
      </div>
    </Section>
  );
}

function AccountSection({ e, onAddAccount, autoSignIn = 0 }: { e: ServerProviderEntry; onAddAccount: (() => void) | null; autoSignIn?: number }) {
  const tr = useWebT();
  const scopeCtx = useSettingsMachineScope();
  const remoteMachineLabel =
    scopeCtx?.scope.kind === "environment" && !scopeCtx.scope.isLocal ? scopeCtx.scope.label : null;
  const call = useProviderCall();
  const act = useAction();
  const a = e.probe.auth;
  const flow = e.authFlow;
  const [other, setOther] = useState(false);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [terminalLine, setTerminalLine] = useState("");
  const [callbackUrl, setCallbackUrl] = useState("");
  const [copied, setCopied] = useState(false);
  const [browserBlocked, setBrowserBlocked] = useState(false);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // oxlint-disable-next-line goat/react-effect-budget -- clear the copy feedback timer when the account view unmounts
  useEffect(() => () => { if (copyTimer.current) clearTimeout(copyTimer.current); }, []);
  // Typed values belong to one instance, flow and step: any change (another provider, a new or cancelled flow) clears them.
  const stepKey = `${e.instanceId}/${flow?.flowId ?? ""}/${flow?.interaction?.id ?? ""}/${flow?.phase ?? ""}`;
  const [typedStepKey, setTypedStepKey] = useState(stepKey);
  if (typedStepKey !== stepKey) { setTypedStepKey(stepKey); setSecrets({}); setTerminalLine(""); setCallbackUrl(""); setOther(false); setBrowserBlocked(false); }
  // Flows this window started, and the ones whose sign-in page it already opened: a host may send the link after the
  // start reply (phase starting, then waiting with authorizationUrl in a providers frame), so it opens once on arrival.
  const started = useRef(new Set<string>());
  const opened = useRef(new Set<string>());
  // The flows whose page was opened, for the labels: opened stays the synchronous once-only guard.
  const [openedFlowIds, setOpenedFlowIds] = useState<ReadonlySet<string>>(() => new Set());
  const markOpened = (flowId: string) => {
    opened.current.add(flowId);
    setOpenedFlowIds((current) => (current.has(flowId) ? current : new Set(current).add(flowId)));
  };
  const openAuthLink = (url: string) => {
    void openProviderAuthUrl(url).then((outcome) => {
      setBrowserBlocked(outcome === "blocked");
    });
  };
  const needsConsent = (st: { interaction?: { type: string; requiresConsent?: boolean } | null } | null | undefined) =>
    st?.interaction?.type === "browser" && st.interaction.requiresConsent === true;
  const openOnce = (flowId: string | null, url: string | null | undefined) => {
    if (!flowId || !url || opened.current.has(flowId)) return;
    markOpened(flowId);
    openAuthLink(url);
  };
  const start = (methodId?: string) => act.run("start", async () => {
    // One flow per instance: another way to sign in replaces the running one (v1 cancels, then starts).
    if (flow && flow.flowId && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying")) {
      await call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId });
    }
    const r = await call<{ flowId?: string | null; authorizationUrl?: string | null; interaction?: { type: string; requiresConsent?: boolean } | null }>("providerAuth.start", { instanceId: e.instanceId, ...(methodId ? { methodId } : {}) });
    markProviderSignInStarted(e.instanceId);
    if (r?.flowId) started.current.add(r.flowId);
    // A step that asks for consent opens nothing until the person chooses Allow.
    if (!needsConsent(r)) openOnce(r?.flowId ?? null, r?.authorizationUrl);
  });
  useEffect(() => { if (autoSignIn > 0) void start(); }, [autoSignIn]); // eslint-disable-line react-hooks/exhaustive-deps -- start sign-in once per finished install this window started
  useEffect(() => {
    if (flow?.flowId && started.current.has(flow.flowId) && flow.phase === "waiting" && !needsConsent(flow)) openOnce(flow.flowId, flow.authorizationUrl);
  }, [flow?.flowId, flow?.phase, flow?.authorizationUrl, flow?.interaction]); // eslint-disable-line react-hooks/exhaustive-deps -- open authorization URL once on flow state transitions without depending on openOnce identity
  const acceptUrl = () => act.run("accept", async () => {
    const action = a.action; if (!action) return;
    const r = await call<{ accepted: boolean }>("server.acceptAcpRegistryUrlAuth", { instanceId: e.instanceId, elicitationId: action.elicitationId });
    if (!r?.accepted) throw new Error(tr("providers.auth.linkInvalid"));
    openUrl(action.url);
  });
  const waiting = flow && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying");
  useProviderSignInReconcile(e.instanceId, { signedIn: e.probe.auth.status === "authenticated", blocked: Boolean(waiting) || act.busy === "start", refresh: () => call("server.refreshProviders", { instanceId: e.instanceId }) });
  const canAuth = e.setup?.canAuthenticate !== false;
  let body;
  // Signed in, account still loading: only while the re-probe runs. A probe that then reports signed out falls through to
  // Sign in, and one that cannot tell the account falls through to the signed-in row.
  if (flow?.phase === "verifying" || (flow?.phase === "succeeded" && a.status !== "authenticated" && isProbeChecking(e.probe))) {
    // Checking the account the browser step signed in: a running check can still be cancelled (the way back out).
    const cancellable = flow.phase === "verifying" && flow.flowId;
    body = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div role="status" aria-live="polite" style={text(15, INK, 600)}>{tr(flow.phase === "verifying" ? "providers.auth.checking" : "providers.auth.confirming")}</div>
        {cancellable ? <div style={{ alignItems: "center", display: "flex", gap: 8 }}><Button disabled={act.busy !== null} onClick={() => void act.run("cancel", () => call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId ?? "" }))}>{tr("providers.action.cancel")}</Button></div> : null}
      </div>
    );
  } else if (waiting) {
    const methods = flow.methods ?? [];
    const step = flow.interaction ?? null;
    const cancel = <Button onClick={() => { setSecrets({}); setTerminalLine(""); void act.run("cancel", () => call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId ?? "" })); }}>{tr("providers.action.cancel")}</Button>;
    const respond = (interactionId: string, response: unknown) => call("providerAuth.respond", { instanceId: e.instanceId, flowId: flow.flowId ?? "", interactionId, response });
    const signInUrl = flowSignInUrl(flow);
    const pageOpened = flow.flowId !== null && openedFlowIds.has(flow.flowId);
    let heading = flow.phase === "starting" && !flow.authorizationUrl ? tr("providers.auth.starting") : tr("providers.auth.finishInBrowser");
    let detail: ReactNode = <div style={text(13, MUTED)}>{flow.message ?? (pageOpened ? tr("providers.auth.pageOpened") : tr("providers.auth.openPage"))}</div>;
    let actions: ReactNode = (
      <>
        {signInUrl ? <Button primary onClick={() => { if (flow.flowId) markOpened(flow.flowId); openAuthLink(signInUrl); }}>{pageOpened ? tr("providers.auth.openBrowserAgain") : tr("providers.auth.openBrowser")}</Button> : null}
        {signInUrl ? <Button onClick={() => void navigator.clipboard?.writeText(signInUrl).then(() => { setCopied(true); if (copyTimer.current) clearTimeout(copyTimer.current); copyTimer.current = setTimeout(() => setCopied(false), 2_000); })}>{tr(copied ? "providers.action.copied" : "providers.auth.copyLink")}</Button> : null}
        {cancel}
      </>
    );
    if (step?.type === "browser" && step.requiresConsent) {
      // v1 browser interaction with consent: the person allows or declines before the provider opens the page.
      heading = tr("providers.auth.consentHeading", { name: titleParts(e).name });
      detail = <div style={text(13, MUTED)}>{flow.message ?? tr("providers.auth.consentDetail")}</div>;
      actions = (
        <>
          <Button primary disabled={act.busy !== null} onClick={() => void act.run("consent", async () => { await respond(step.id, { type: "browser", action: "accept" }); openAuthLink(step.url); })}>{tr("providers.auth.allow")}</Button>
          <Button disabled={act.busy !== null} onClick={() => void act.run("consent", () => respond(step.id, { type: "browser", action: "decline" }))}>{tr("providers.auth.decline")}</Button>
          {cancel}
        </>
      );
    }
    if (step?.type === "credentials") {
      heading = tr("providers.auth.credentialsHeading");
      detail = <CredentialsForm fields={step.fields} values={secrets} onChange={setSecrets} />;
      actions = (
        <>
          <Button primary disabled={act.busy !== null || step.fields.some((f) => !(secrets[f.name] ?? "").trim())}
            onClick={() => void act.run("respond", async () => {
              const values = Object.fromEntries(step.fields.map((f) => [f.name, secrets[f.name] ?? ""]));
              setSecrets({});
              await respond(step.id, { type: "credentials", values });
            })}>{tr("providers.auth.signIn")}</Button>
          {cancel}
        </>
      );
    } else if (step?.type === "deviceCode") {
      heading = tr("providers.auth.deviceCodeHeading");
      detail = (
        <ProtectedSecretValue
          value={step.userCode}
          label={tr("providers.auth.deviceCodeHeading")}
          allowCopy
        />
      );
      actions = (
        <>
          <Button primary onClick={() => openAuthLink(step.url)}>{tr("providers.auth.openSignInPage")}</Button>
          <Button onClick={() => void navigator.clipboard?.writeText(step.url).then(() => { setCopied(true); if (copyTimer.current) clearTimeout(copyTimer.current); copyTimer.current = setTimeout(() => setCopied(false), 2_000); })}>{tr(copied ? "providers.action.copied" : "providers.auth.copyLink")}</Button>
          {cancel}
        </>
      );
    } else if (step?.type === "terminal") {
      // Input goes to the provider's sign-in terminal once, with Enter; it may be a secret, so it is masked and not kept.
      const sendLine = () => { const data = terminalLine + "\r"; setTerminalLine(""); void act.run("terminal", () => respond(step.id, { type: "terminal", data })); };
      const transcript = <SignInTranscript output={step.output} onOpen={openUrl} />;
      const input = <><TerminalLineInput label={tr("providers.auth.terminalAria")} placeholder={tr("providers.auth.terminalPlaceholder")} value={terminalLine} onChange={setTerminalLine} onSend={sendLine} /><Button disabled={act.busy !== null} onClick={sendLine}>{tr("providers.auth.send")}</Button></>;
      // With a sign-in page (Claude's one-click link) the person finishes in the browser; the terminal stays for a code the
      // page may show instead, or the printed link a browser on another device can use.
      heading = tr(signInUrl ? "providers.auth.finishInBrowser" : "providers.auth.terminalHeading");
      detail = signInUrl ? <div style={{ display: "flex", flexDirection: "column", gap: 8 }}><div style={text(13, MUTED)}>{tr(pageOpened ? "providers.auth.pageOpened" : "providers.auth.openPage")}</div><div style={text(12, MUTED)}>{tr("providers.auth.pasteCode")}</div><div style={{ alignItems: "center", display: "flex", gap: 8 }}>{input}</div>{transcript}</div> : transcript;
      if (!signInUrl) actions = <>{input}{cancel}</>;
    }
    const acceptsCallback = flowAcceptsCallback(flow);
    const complete = () => {
      const pasted = callbackUrl.trim();
      setCallbackUrl("");
      void act.run("complete", () => call("providerAuth.complete", { instanceId: e.instanceId, flowId: flow.flowId ?? "", callbackUrl: pasted }));
    };
    body = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div role="status" aria-live="polite" style={text(15, INK, 600)}>{heading}</div>
        <RemoteAuthStatusCard remoteMachineLabel={remoteMachineLabel} loopbackRelay={flow.loopbackRelay} browserBlocked={browserBlocked} />
        {signInUrl && !needsConsent(flow) ? <code style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", userSelect: "text", minWidth: 0, maxWidth: "100%" }}>{signInUrl}</code> : null}
        {detail}
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>{actions}</div>
        {acceptsCallback ? <ManualCallbackPasteBox value={callbackUrl} busy={act.busy !== null} onChange={setCallbackUrl} onSubmit={complete} /> : null}
        {flow.expiresAt ? <div style={text(12, FAINT)}>{tr("providers.auth.linkExpires", { time: formatAuthClockTime(flow.expiresAt) })}</div> : null}
        {methods.length > 0 ? (
          <>
            <LinkButton onClick={() => setOther((o) => !o)} expanded={other}>
              <Chevron open={other} /><span style={text(13, MUTED, 500)}>{tr("providers.auth.otherWay")}</span>
              <span style={text(12, FAINT)}>{methods.map((m) => m.name).join(" · ")}</span>
            </LinkButton>
            {other ? <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>{methods.map((m) => <Button key={m.id} onClick={() => void start(m.id)}>{m.name}</Button>)}</div> : null}
          </>
        ) : null}
      </div>
    );
  } else if ((flow?.phase === "failed" || flow?.phase === "cancelled") && a.status !== "authenticated") {
    const failed = flow.phase === "failed";
    body = (
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <Row label={tr("providers.auth.account")} actions={canAuth ? <Button primary onClick={() => void start()} disabled={act.busy !== null}>{tr(failed ? "providers.auth.tryAgain" : "providers.auth.signIn")}</Button> : null}>
          <span role="status" aria-live="polite">{tr(failed ? "providers.auth.didNotFinish" : "providers.auth.cancelled")}</span>
          {failed ? <div style={text(13, MUTED)}>{flow.message ?? tr("providers.auth.failed")}</div> : null}
        </Row>
        {canAuth && flow.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}
      </div>
    );
  } else if (a.status === "authenticated" || (a.status === "unknown" && flow?.phase === "succeeded")) {
    const who = [a.email ? maskEmail(a.email) : null, a.label].filter(Boolean).join(" · ") || tr("providers.auth.signedIn");
    const showAlts = Boolean(act.error || flow?.phase === "failed" || flow?.phase === "cancelled");
    body = (<div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <Row label={tr("providers.auth.signedInAs")} actions={<>{canAuth ? <Button onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.changeAccount")}</Button> : null}{a.canLogout ? <Button onClick={() => void act.run("logout", () => call("providerAuth.logout", { instanceId: e.instanceId }))} disabled={act.busy !== null}>{tr("providers.auth.signOut")}</Button> : null}</>}>{who}{flow?.phase === "failed" ? <div style={text(13, MUTED)}>{flow.message ?? tr("providers.auth.failed")}</div> : null}</Row>
      {showAlts && canAuth && flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}
    </div>);
  } else if (a.action) {
    body = <Row label={tr("providers.auth.account")} actions={<Button primary onClick={() => void acceptUrl()} disabled={act.busy !== null}>{tr("providers.auth.continue")}</Button>}>{tr("providers.auth.notSignedIn")}</Row>;
  } else if (a.status === "unauthenticated") {
    body = <div style={{ display: "flex", flexDirection: "column", gap: 6 }}><Row label={tr("providers.auth.account")} actions={canAuth ? <Button primary onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.signIn")}</Button> : null}>{tr("providers.auth.notSignedIn")}</Row>{canAuth && flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}</div>;
  } else if (a.status === "unknown" && canAuth && e.enabled && e.probe.installed && e.probe.status !== "error" && e.probe.status !== "disabled") {
    body = <div style={{ display: "flex", flexDirection: "column", gap: 6 }}><Row label={tr("providers.auth.account")} actions={<Button primary onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.signIn")}</Button>}>{e.probe.message ?? tr("providers.auth.notSignedIn")}</Row>{flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}</div>;
  } else {
    const routed = routedVia(e);
    body = <Row label={tr("providers.auth.account")}>{routed ? tr("providers.auth.routedNoSignIn", { endpoint: routed }) : e.driver === "omo" ? tr("providers.auth.usesPi") : tr("providers.auth.usesOwn")}</Row>;
  }
  return (
    <>
      <Section title={tr("providers.auth.account")}>
        {body}
        <AntigravityLoginNote e={e} />
        <ErrorLine error={act.error} />
        {onAddAccount ? (
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, paddingTop: 4 }}>
            {SEPARATE_ACCOUNT_DRIVERS.has(e.driver) ? (
              <>
                <LinkButton onClick={onAddAccount}><Plus /><span style={text(13, INK, 500)}>{tr("providers.auth.addAccount")}</span></LinkButton>
                <span style={text(12, FAINT)}>{tr("providers.auth.addAccountNote")}</span>
              </>
            ) : (
              <>
                <LinkButton disabled><Plus /><span style={text(13, INK, 500)}>{tr("providers.auth.addAccount")}</span></LinkButton>
                <span style={text(12, FAINT)}>{tr("providers.auth.addAccountLater", { name: titleParts(e).name })}</span>
              </>
            )}
          </div>
        ) : null}
      </Section>
      {/* Grok's per-slot sign-in runs through this section's flow: a running sign-in is cancelled first, the
          sign-in page opens once, and the reconcile after a finished sign-in applies to it too. */}
      <GrokAuthSection e={e} onSignIn={(methodId) => void start(methodId)} signInBusy={act.busy !== null} />
    </>
  );
}

function validIsoTime(value: string | undefined): string | null {
  return typeof value === "string" && Number.isFinite(Date.parse(value)) ? value : null;
}

function formatResetCountdown(deltaMs: number): string {
  if (deltaMs < 60_000) return webT("providers.usage.resetsSoon");
  const totalMins = Math.round(deltaMs / 60_000);
  if (totalMins < 60) return webT("providers.usage.resetsMinutes", { minutes: totalMins });
  const totalHours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (totalHours < 24) return mins > 0 ? webT("providers.usage.resetsHoursMinutes", { hours: totalHours, minutes: mins }) : webT("providers.usage.resetsHours", { hours: totalHours });
  const days = Math.floor(totalHours / 24);
  const hours = totalHours % 24;
  return hours > 0 ? webT("providers.usage.resetsDaysHours", { days, hours }) : webT("providers.usage.resetsDays", { days });
}

function formatUsageResetNote(resetMs: number | null, now: number, stale: boolean): string | null {
  if (resetMs === null) return stale ? webT("providers.usage.stale") : null;
  const resetText = resetMs <= now ? webT("providers.usage.resetting") : formatResetCountdown(resetMs - now);
  return stale ? webT("providers.usage.staleWith", { reset: resetText }) : resetText;
}

export function UsageSection({ e, now }: { e: ServerProviderEntry; now: number }) {
  const tr = useWebT();
  const usage = e.usage;
  if (!usage) return null;
  const checkedAt = validIsoTime(usage.checkedAt);

  if (usage.status === "unavailable") {
    return (
      <Section title={tr("providers.usage.title")}>
        <Row label={tr("providers.usage.limits")}>
          <span style={text(13, MUTED)}>{tr("providers.usage.unavailable")}</span>
        </Row>
        {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
      </Section>
    );
  }

  if (!Array.isArray(usage.windows) || usage.windows.length === 0) return null;
  const isStale = usage.status === "stale";

  return (
    <Section title={tr("providers.usage.title")}>
      {usage.windows.map((w) => {
        const clampedUsed = Number.isFinite(w.usedPercent) ? Math.max(0, Math.min(100, w.usedPercent)) : 0;
        const leftPercent = Math.max(0, Math.min(100, Math.round(100 - clampedUsed)));
        const resetsAt = validIsoTime(w.resetsAt);
        const resetMs = resetsAt !== null ? Date.parse(resetsAt) : null;
        const resetPassed = resetMs !== null && resetMs <= now;
        const dimmed = isStale || resetPassed;
        const resetNote = formatUsageResetNote(resetMs, now, isStale);
        return (
          <Row key={w.id} label={w.label}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <div style={{ alignItems: "baseline", display: "flex", gap: 8, justifyContent: "space-between" }}>
                <span style={text(13, dimmed ? MUTED : INK, 500)}>{tr("providers.usage.left", { percent: leftPercent })}</span>
                {resetNote ? <span style={text(12, FAINT)}>{resetNote}</span> : null}
              </div>
              <div
                role="progressbar"
                aria-label={tr("providers.usage.remainingAria", { label: w.label })}
                aria-valuenow={leftPercent}
                aria-valuemin={0}
                aria-valuemax={100}
                style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4, width: "100%" }}
              >
                <div
                  style={{
                    backgroundColor: dimmed ? "var(--goat2-status-idle, #B4B4B4)" : leftPercent < 20 ? "var(--goat2-danger, #D83A3A)" : INK,
                    borderRadius: 99,
                    height: 4,
                    width: `${leftPercent}%`,
                  }}
                />
              </div>
            </div>
          </Row>
        );
      })}
      {checkedAt ? <div style={text(12, FAINT)}>{tr("providers.usage.asOf", { time: formatAuthClockTime(checkedAt) })}</div> : null}
    </Section>
  );
}

function ModelsSection({ e }: { e: ServerProviderEntry }) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const models = e.probe.models;
  const canRefreshModels = e.enabled && e.probe.installed;
  const refreshing = act.busy === "refresh-models";
  const refreshModels = () => act.run("refresh-models", async () => {
    await call("server.refreshProviders", { instanceId: e.instanceId, refreshModels: true });
  });
  const refreshAction = canRefreshModels ? (
    <Button actionId="refresh-models" disabled={act.busy !== null} onClick={() => void refreshModels()}>
      <RefreshIcon />
      {refreshing ? tr("providers.models.refreshing") : tr("providers.models.refresh")}
    </Button>
  ) : null;
  if (models.length === 0) {
    return (
      <Section title={tr("providers.models.title")}>
        <Row label={tr("providers.models.available")} actions={refreshAction}>
          {e.probe.installed ? tr("providers.models.noneYet") : tr("providers.models.afterInstall")}
        </Row>
        <ErrorLine error={act.error} />
      </Section>
    );
  }
  const def = models.find((m) => m.isDefault) ?? models[0];
  const names = models.map((m) => m.name);
  const shown = names.slice(0, 3).join(", ");
  return (
    <Section title={tr("providers.models.title")}>
      {def ? <Row label={tr("providers.models.default")} actions={refreshAction}>{def.name}</Row> : null}
      <Row label={tr("providers.models.available")}>{names.length > 3 ? tr("providers.models.andMore", { models: shown, count: names.length - 3 }) : shown}</Row>
      <ErrorLine error={act.error} />
    </Section>
  );
}

/** Board 2LET-2: the cloud counterpart, off; GOAT 2 runs cloud work in a later part. */
function CloudSection({ cloud }: { cloud: string }) {
  const tr = useWebT();
  const c = CLOUD[cloud]; if (!c) return null;
  return (
    <Section title={tr("providers.cloud.section")}>
      <div style={{ alignItems: "start", borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", gap: 12, padding: 14 }}>
        <Logo icon={{ driver: cloud }} tile={32} />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
          <div style={text(14, INK, 600)}>{c.label}</div>
          <div style={text(13, MUTED)}>{c.blurbOptIn}</div>
          <div style={text(12, FAINT)}>{tr("providers.cloud.offNote")}</div>
        </div>
        <Toggle on={false} disabled label={tr("providers.detail.toggleAria", { name: c.label })} title={tr("providers.cloud.later")} />
      </div>
    </Section>
  );
}

const ACP_DISTRIBUTIONS: ReadonlyArray<readonly [string, { key: WebTranslationKey } | { text: string }]> = [
  ["auto", { key: "providers.details.distAuto" }],
  ["binary", { key: "providers.details.distBinary" }],
  ["npx", { text: "npx" }],
  ["uvx", { text: "uvx" }],
];

const optionLabel = (label: { key: WebTranslationKey } | { text: string }, tr: (key: WebTranslationKey) => string) => ("key" in label ? tr(label.key) : label.text);

/** Match GOAT v1 `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN` (`100_000..=1_000_000`). */
const CLAUDE_AUTO_COMPACT_WINDOW_PATTERN = /^(?:[1-9]\d{5}|1000000)$/;

export function validateAutoCompactWindow(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return CLAUDE_AUTO_COMPACT_WINDOW_PATTERN.test(trimmed)
    ? null
    : webT("providers.details.autoCompactInvalid");
}

/** Validate OpenCode external `serverUrl` (`http://` or `https://`, no embedded credentials). */
export function validateOpenCodeServerUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/[\r\n\0\s]/.test(trimmed)) {
    return webT("providers.details.urlInvalid");
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return webT("providers.details.urlScheme");
    }
    if (parsed.username || parsed.password) {
      return webT("providers.details.urlCredentials");
    }
    return null;
  } catch {
    return webT("providers.details.urlInvalid");
  }
}

function DetailsRow({ e, open, onToggle }: { e: ServerProviderEntry; open: boolean; onToggle: () => void }) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const [name, setName] = useState(e.displayName ?? "");
  const [program, setProgram] = useState("");
  const [launchArgs, setLaunchArgs] = useState("");
  const [autoCompactWindow, setAutoCompactWindow] = useState("");
  const [autoCompactError, setAutoCompactError] = useState<string | null>(null);
  const [opencodeServerUrl, setOpencodeServerUrl] = useState("");
  const [opencodeServerUrlError, setOpencodeServerUrlError] = useState<string | null>(null);
  const [opencodeServerPassword, setOpencodeServerPassword] = useState("");
  const [home, setHome] = useState("");
  const [shadowHome, setShadowHome] = useState("");
  const [agyMethod, setAgyMethod] = useState(() => {
    const t = e.probe.auth.type;
    return t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t) ? t : "oauth-personal";
  });
  const [agyApiKey, setAgyApiKey] = useState("");
  const [agyGcpProject, setAgyGcpProject] = useState("");
  const [agyGcpLocation, setAgyGcpLocation] = useState("");
  const [acpCommandPath, setAcpCommandPath] = useState("");
  const [acpCommandArgs, setAcpCommandArgs] = useState("");
  const [acpAuthMethodId, setAcpAuthMethodId] = useState("");
  const [acpDistribution, setAcpDistribution] = useState("auto");
  const [varName, setVarName] = useState("");
  const [varValue, setVarValue] = useState("");
  // The draft follows the entry during render: a new instance resets the form, a new display name the name, and a
  // reported Antigravity auth mode is adopted; signed out (no auth.type) keeps the selected mode (e.g. oauth-business).
  const [draftSource, setDraftSource] = useState({ instanceId: e.instanceId, displayName: e.displayName, authType: e.probe.auth.type });
  if (draftSource.instanceId !== e.instanceId || draftSource.displayName !== e.displayName || draftSource.authType !== e.probe.auth.type) {
    setDraftSource({ instanceId: e.instanceId, displayName: e.displayName, authType: e.probe.auth.type });
    const t = e.probe.auth.type;
    const reportedAgyMethod = t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t) ? t : null;
    if (draftSource.instanceId !== e.instanceId) {
      setName(e.displayName ?? "");
      setAgyMethod(reportedAgyMethod ?? "oauth-personal");
      setProgram(""); setLaunchArgs(""); setAutoCompactWindow(""); setAutoCompactError(null);
      setOpencodeServerUrl(""); setOpencodeServerUrlError(null); setOpencodeServerPassword("");
      setHome(""); setShadowHome("");
      setAgyApiKey(""); setAgyGcpProject(""); setAgyGcpLocation("");
      setAcpCommandPath(""); setAcpCommandArgs(""); setAcpAuthMethodId(""); setAcpDistribution("auto");
      setVarName(""); setVarValue("");
    } else if (draftSource.displayName !== e.displayName) setName(e.displayName ?? "");
    if (draftSource.instanceId === e.instanceId && draftSource.authType !== e.probe.auth.type && reportedAgyMethod) setAgyMethod(reportedAgyMethod);
  }
  const config = e.config ?? [];
  const variables = e.environment ?? [];
  const homeKey = HOME_KEYS[e.driver];
  const customHome = homeKey ? config.includes(homeKey) : false;
  const isClaude = e.driver === "claudeAgent";
  const isOpencode = e.driver === "opencode";
  const isCodexExtra = e.driver === "codex" && e.instanceId !== e.driver;
  const isAntigravity = e.driver === "antigravity";
  const isDefaultAntigravity = isAntigravity && e.instanceId === e.driver;
  const isAcp = e.driver === "acpRegistry";
  const showMiniMaxQuota = isAcp && (e.acpAgentId === "minimax-code" || config.includes("source") || config.includes("readMiniMaxCodeQuota"));
  // Board 1PBB-2 / principle 5: the collapsed row prints what is inside.
  const summary = [
    e.probe.binaryPath ? tr("providers.details.summary.program", { path: e.probe.binaryPath }) : null,
    config.includes("launchArgs") ? tr("providers.details.summary.customArgs") : null,
    config.includes("autoCompactWindow") ? tr("providers.details.summary.autoCompact") : null,
    config.includes("serverUrl") ? tr("providers.details.summary.externalServer") : null,
    isDefaultAntigravity && config.includes("useSystemLogin") ? tr("providers.details.summary.agySystemLogin") : null,
    variables.length ? tr(variables.length === 1 ? "providers.details.summary.variablesOne" : "providers.details.summary.variablesOther", { count: variables.length }) : null,
    customHome ? tr("providers.details.summary.customHome") : null,
    config.includes("shadowHomePath") ? tr("providers.details.summary.shadowHome") : null,
    tr("providers.details.summary.id", { id: e.instanceId }),
  ].filter(Boolean).join(" · ");
  // Settings go to the host with set_provider_instance (lane E: config keys per driver, variables write-only; the
  // providers frame lists names only). Omitted keys stay; null removes.
  const patch = (key: string, body: { config?: Record<string, string | null>; environment?: Array<{ name: string; value: string | null; sensitive?: boolean }> }) =>
    act.run(key, () => call("goat2.setProviderInstance", { ...wireInstance(e, {}), ...body }));
  const save = () => act.run("name", () => call("goat2.setProviderInstance", wireInstance(e, { displayName: name.trim() || null })));
  // Fields lock while a write is in flight, so a success handler that clears its field never wipes the next entry.
  const field = (label: string, value: string, set: (v: string) => void, placeholder: string, secret = false) => (
    <input aria-label={label} value={value} placeholder={placeholder} type={secret ? "password" : "text"} autoComplete="off" onChange={(ev) => set(ev.target.value)}
      disabled={act.busy !== null}
      style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", opacity: act.busy !== null ? 0.6 : 1, ...text(13) }} />
  );
  const selectStyle = {
    appearance: "none" as const, WebkitAppearance: "none" as const,
    boxSizing: "border-box" as const, height: 28, padding: "0 28px 0 9px", borderRadius: 7, border: "1px solid var(--goat2-input-border, #DFDFDF)",
    backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", opacity: act.busy !== null ? 0.6 : 1, ...text(13),
  };
  const installRunning = Boolean(e.install && INSTALLING.has(e.install.phase));
  const canReinstall = e.probe.installed && e.setup?.canInstall === true && !installRunning;
  // Only a CLI this machine's GOAT installed itself can be removed here (the host says so with canRemove).
  const canRemoveCli = !isAcp && e.install?.canRemove === true && !installRunning;
  const removeCli = () => act.run("remove-cli", async () => {
    const confirmed = await confirmDialog(tr("providers.details.removeCliConfirm", { name: titleParts(e).name }), { variant: "destructive", initialFocus: "cancel" });
    if (confirmed) await call("providerInstall.remove", { instanceId: e.instanceId });
  });
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingBlock: 16 }}>
      <LinkButton onClick={onToggle} expanded={open} title={summary}>
        {/* Truncate long program paths to a single line; full summary stays in HintTooltip and expanded rows. */}
        <Chevron open={open} /><span style={{ ...text(13, INK, 500), flexShrink: 0, whiteSpace: "nowrap" }}>{tr("providers.details.title")}</span><span style={{ ...text(12, FAINT), flex: "1 1 0%", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{summary}</span>
      </LinkButton>
      {open ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingLeft: 22 }}>
          <Row label={tr("providers.details.program")} actions={config.includes("binaryPath")
            ? <Button onClick={() => void patch("program-clear", { config: { binaryPath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
            : <Button onClick={() => void patch("program", { config: { binaryPath: program.trim() } }).then((ok) => { if (ok) setProgram(""); })} disabled={act.busy !== null || !program.trim()}>{tr("providers.action.set")}</Button>}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.binaryPath ?? tr("providers.details.notFound")}{config.includes("binaryPath") ? <span style={{ color: FAINT }}>{" · "}{tr("providers.details.setHere")}</span> : null}</span>
              {!config.includes("binaryPath") ? field(tr("providers.details.programPath"), program, setProgram, tr("providers.details.programPlaceholder")) : null}
            </div>
          </Row>
          <Row label={tr("providers.details.launchArgs")} actions={config.includes("launchArgs")
            ? <Button onClick={() => void patch("launch-args-clear", { config: { launchArgs: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
            : <Button onClick={() => void patch("launch-args", { config: { launchArgs: launchArgs.trim() } }).then((ok) => { if (ok) setLaunchArgs(""); })} disabled={act.busy !== null || !launchArgs.trim()}>{tr("providers.action.set")}</Button>}>
            {config.includes("launchArgs") ? tr("providers.details.launchArgsSet") : field(tr("providers.details.launchArgs"), launchArgs, setLaunchArgs, tr("providers.details.launchArgsPlaceholder"))}
          </Row>
          {isClaude ? (
            <Row label={tr("providers.details.autoCompact")} actions={config.includes("autoCompactWindow")
              ? <Button onClick={() => { setAutoCompactError(null); void patch("auto-compact-clear", { config: { autoCompactWindow: null } }); }} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
              : <Button onClick={() => {
                  const trimmed = autoCompactWindow.trim();
                  const validationError = validateAutoCompactWindow(trimmed);
                  if (validationError) { setAutoCompactError(validationError); return; }
                  setAutoCompactError(null);
                  void patch("auto-compact", { config: { autoCompactWindow: trimmed } }).then((ok) => { if (ok) setAutoCompactWindow(""); });
                }} disabled={act.busy !== null || !autoCompactWindow.trim()}>{tr("providers.action.set")}</Button>}>
              {config.includes("autoCompactWindow") ? (
                tr("providers.details.configured")
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  {field(tr("providers.details.autoCompact"), autoCompactWindow, (v) => {
                    setAutoCompactWindow(v);
                    setAutoCompactError(v.trim() ? validateAutoCompactWindow(v) : null);
                  }, tr("providers.details.autoCompactPlaceholder"))}
                  <ErrorLine error={autoCompactError} />
                </div>
              )}
            </Row>
          ) : null}
          {isOpencode ? (
            <>
              <Row label={tr("providers.details.serverUrl")} actions={config.includes("serverUrl")
                ? <Button onClick={() => { setOpencodeServerUrlError(null); void patch("opencode-url-clear", { config: { serverUrl: null } }); }} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
                : <Button onClick={() => {
                    const trimmed = opencodeServerUrl.trim();
                    const validationError = validateOpenCodeServerUrl(trimmed);
                    if (validationError) { setOpencodeServerUrlError(validationError); return; }
                    setOpencodeServerUrlError(null);
                    void patch("opencode-url", { config: { serverUrl: trimmed } }).then((ok) => { if (ok) setOpencodeServerUrl(""); });
                  }} disabled={act.busy !== null || !opencodeServerUrl.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("serverUrl") ? (
                  tr("providers.details.configured")
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    {field(tr("providers.details.serverUrl"), opencodeServerUrl, (v) => {
                      setOpencodeServerUrl(v);
                      setOpencodeServerUrlError(v.trim() ? validateOpenCodeServerUrl(v) : null);
                    }, "http://127.0.0.1:4096")}
                    <ErrorLine error={opencodeServerUrlError} />
                  </div>
                )}
              </Row>
              <Row label={tr("providers.details.serverPassword")} actions={config.includes("serverPassword")
                ? <Button onClick={() => void patch("opencode-password-clear", { config: { serverPassword: null } })} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
                : <Button onClick={() => { const val = opencodeServerPassword.trim(); setOpencodeServerPassword(""); void patch("opencode-password", { config: { serverPassword: val } }); }} disabled={act.busy !== null || !opencodeServerPassword.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("serverPassword") ? tr("providers.details.configured") : field(tr("providers.details.serverPassword"), opencodeServerPassword, setOpencodeServerPassword, tr("providers.details.serverPasswordPlaceholder"), true)}
              </Row>
            </>
          ) : null}
          {homeKey ? (
            <Row label={tr("providers.details.homeFolder")} actions={customHome
              ? <Button onClick={() => void patch("home-clear", { config: { [homeKey]: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
              : <Button onClick={() => void patch("home", { config: { [homeKey]: home.trim() } }).then((ok) => { if (ok) setHome(""); })} disabled={act.busy !== null || !home.trim()}>{tr("providers.action.set")}</Button>}>
              {customHome ? tr("providers.details.customHomeSet") : field(tr("providers.details.homeFolder"), home, setHome, tr("providers.details.homePlaceholder"))}
            </Row>
          ) : null}
          {isCodexExtra ? (
            <Row label={tr("providers.details.shadowHome")} actions={config.includes("shadowHomePath")
              ? <Button onClick={() => void patch("shadow-home-clear", { config: { shadowHomePath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
              : <Button onClick={() => void patch("shadow-home", { config: { shadowHomePath: shadowHome.trim() } }).then((ok) => { if (ok) setShadowHome(""); })} disabled={act.busy !== null || !shadowHome.trim()}>{tr("providers.action.set")}</Button>}>
              {config.includes("shadowHomePath") ? tr("providers.details.shadowHomeSet") : field(tr("providers.details.shadowHome"), shadowHome, setShadowHome, tr("providers.details.shadowHomePlaceholder"))}
            </Row>
          ) : null}
          {isAntigravity ? (
            <AntigravityDetailsFields
              isDefaultAntigravity={isDefaultAntigravity}
              config={config}
              busy={act.busy !== null}
              selectStyle={selectStyle}
              agyMethod={agyMethod}
              setAgyMethod={setAgyMethod}
              agyApiKey={agyApiKey}
              setAgyApiKey={setAgyApiKey}
              agyGcpProject={agyGcpProject}
              setAgyGcpProject={setAgyGcpProject}
              agyGcpLocation={agyGcpLocation}
              setAgyGcpLocation={setAgyGcpLocation}
              patch={patch}
              field={field}
            />
          ) : null}
          {isAcp ? (
            <>
              <Row label={tr("providers.catalog.customCommandPath")} actions={config.includes("commandPath")
                ? <Button onClick={() => void patch("acp-cmd-clear", { config: { commandPath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-cmd", { config: { commandPath: acpCommandPath.trim() } }).then((ok) => { if (ok) setAcpCommandPath(""); })} disabled={act.busy !== null || !acpCommandPath.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("commandPath") ? tr("providers.details.customCommandSet") : field(tr("providers.details.acpCommandPath"), acpCommandPath, setAcpCommandPath, tr("providers.details.acpCommandPathPlaceholder"))}
              </Row>
              <Row label={tr("providers.details.commandArgs")} actions={config.includes("commandArgs")
                ? <Button onClick={() => void patch("acp-args-clear", { config: { commandArgs: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-args", { config: { commandArgs: acpCommandArgs.trim() } }).then((ok) => { if (ok) setAcpCommandArgs(""); })} disabled={act.busy !== null || !acpCommandArgs.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("commandArgs") ? tr("providers.details.commandArgsSet") : field(tr("providers.details.acpCommandArgs"), acpCommandArgs, setAcpCommandArgs, "acp --stdio")}
              </Row>
              <Row label={tr("providers.details.authMethod")} actions={config.includes("authMethodId")
                ? <Button onClick={() => void patch("acp-auth-clear", { config: { authMethodId: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-auth", { config: { authMethodId: acpAuthMethodId.trim() } }).then((ok) => { if (ok) setAcpAuthMethodId(""); })} disabled={act.busy !== null || !acpAuthMethodId.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("authMethodId") ? tr("providers.details.authMethodSet") : field(tr("providers.details.acpAuthMethod"), acpAuthMethodId, setAcpAuthMethodId, tr("providers.details.authMethodPlaceholder"))}
              </Row>
              <Row label={tr("providers.details.distribution")} actions={config.includes("distribution")
                ? <Button onClick={() => {
                  const prev = acpDistribution;
                  setAcpDistribution("auto");
                  void patch("acp-dist-clear", { config: { distribution: null } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                }} disabled={act.busy !== null}>{tr("providers.details.useAuto")}</Button>
                : null}>
                <select aria-label={tr("providers.details.distributionAria")} value={acpDistribution} disabled={act.busy !== null} style={selectStyle}
                  onChange={(ev) => {
                    const prev = acpDistribution;
                    const next = ev.target.value;
                    setAcpDistribution(next);
                    void patch("acp-dist", { config: { distribution: next } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                  }}>
                  {ACP_DISTRIBUTIONS.map(([id, label]) => <option key={id} value={id}>{optionLabel(label, tr)}</option>)}
                </select>
              </Row>
              {showMiniMaxQuota ? (
                <Row label={tr("providers.details.minimaxQuota")}>
                  <Toggle on={config.includes("readMiniMaxCodeQuota")} label={tr("providers.details.minimaxQuotaAria")} disabled={act.busy !== null}
                    onChange={(on) => void patch("minimax-quota", { config: { readMiniMaxCodeQuota: on ? "true" : "false" } })} />
                </Row>
              ) : null}
            </>
          ) : null}
          <Row label={tr("providers.details.variables")}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {variables.length === 0 ? <span style={{ color: FAINT }}>{tr("providers.details.none")}</span> : variables.map((v) => (
                <span key={v} style={{ alignItems: "center", display: "flex", gap: 8 }}>
                  <span style={{ fontFamily: "ui-monospace, Menlo, monospace", fontSize: 12 }}>{v}</span>
                  <Button label={tr("providers.details.removeVar", { name: v })} onClick={() => void patch(`var-${v}`, { environment: [{ name: v, value: null }] })} disabled={act.busy !== null}>{tr("providers.action.remove")}</Button>
                </span>
              ))}
              <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
                {field(tr("providers.details.varName"), varName, setVarName, "NAME")}
                {field(tr("providers.details.varValue"), varValue, setVarValue, tr("providers.details.varValuePlaceholder"), true)}
                <Button disabled={act.busy !== null || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(varName.trim())}
                  onClick={() => { const nm = varName.trim(); const val = varValue; setVarValue(""); void patch("var-add", { environment: [{ name: nm, value: val, sensitive: true }] }).then((ok) => { if (ok) setVarName(""); }); }}>{tr("providers.action.add")}</Button>
              </span>
            </div>
          </Row>
          <Row
            label={tr("providers.details.version")}
            actions={e.probe.installed ? (
              <>
                {canReinstall ? (
                  <Button
                    actionId="reinstall"
                    disabled={act.busy !== null}
                    onClick={() => void act.run("reinstall", () => call("providerInstall.start", { instanceId: e.instanceId }))}
                  >
                    {act.busy === "reinstall" ? tr("providers.action.reinstalling") : tr("providers.action.reinstall")}
                  </Button>
                ) : null}
                {/* An install with the vendor's installer always takes the latest release, so it is also the update. */}
                {canReinstall ? (
                  <Button actionId="update-cli" disabled={act.busy !== null} onClick={() => void act.run("update", () => call("server.updateProvider", { instanceId: e.instanceId, provider: e.driver }))}>
                    {act.busy === "update" ? tr("providers.action.installing") : tr("providers.details.updateCli")}
                  </Button>
                ) : null}
              </>
            ) : undefined}
          >
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.version ?? tr("providers.details.unknown")}</span>
              {e.probe.installed && e.setup?.canInstall !== true ? <span style={text(12, FAINT)}>{tr("providers.details.updateElsewhere")}</span> : null}
            </div>
          </Row>
          {canRemoveCli ? (
            <Row
              label={tr("providers.details.managedCli")}
              actions={<Button danger actionId="remove-cli" disabled={act.busy !== null} onClick={() => void removeCli()}>{act.busy === "remove-cli" ? tr("providers.action.removing") : tr("providers.details.removeCli")}</Button>}
            >
              <span style={text(12, FAINT)}>{tr("providers.details.removeCliHint")}</span>
            </Row>
          ) : null}
          <Row label={tr("providers.details.instanceId")}>{e.instanceId}</Row>
          {e.driver !== "acpRegistry" ? (
            <Row label={tr("providers.details.accountLabel")} actions={<Button onClick={() => void save()} disabled={act.busy !== null || name.trim() === (e.displayName ?? "")}>{tr("providers.action.save")}</Button>}>
              {field(tr("providers.details.accountLabel"), name, setName, tr("providers.details.accountLabelPlaceholder"))}
            </Row>
          ) : null}
          <ErrorLine error={act.error} />
        </div>
      ) : null}
    </div>
  );
}

/** The home-folder setting each driver takes (lane E providers module: codex and claudeAgent homePath). */
const HOME_KEYS: Readonly<Record<string, string>> = { codex: "homePath", claudeAgent: "homePath" };

/** Opens an http(s) sign-in or docs link in the system browser (the desktop shell's window-open handler). The wire's
 * SignInUrl scheme check is case-insensitive, so this one is too. */
export function openUrl(url: string) {
  const safe = safeHttpUrl(url);
  if (safe) window.open(safe, "_blank", "noopener,noreferrer");
}

