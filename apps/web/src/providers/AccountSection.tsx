// One account's sign-in (board 1Q0P-2): who is signed in, and every step of a running sign-in flow. Settings > Providers
// shows it on the provider's page and the add-account dialog shows it as its second step.
import "../i18n/groups/providers.ts";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT } from "../i18n/index.ts";
import { ProtectedSecretValue } from "../components/ProtectedSecretValue.tsx";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { AntigravityLoginNote } from "./AntigravityAuthSection.tsx";
import { useCopyFeedback } from "./catalogActions.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { GrokAuthSection } from "./GrokAuthSection.tsx";
import { openUrl } from "./providerInstance.ts";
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
import { markProviderSignInStarted, useProviderSignInReconcile } from "./providerSignInReconcile.ts";
import { SignInTranscript, TerminalLineInput } from "./SignInTerminal.tsx";
import { Button, Chevron, ErrorLine, FAINT, INK, LinkButton, MUTED, Plus, Row, Section, text } from "./ui.tsx";
import { SEPARATE_ACCOUNT_DRIVERS, isProbeChecking, maskEmail, routedVia, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

export function AccountSection({ e, onAddAccount, autoSignIn = 0, autoSignInMethod, onSignOut, hideCancel = false }: {
  e: ServerProviderEntry; onAddAccount: (() => void) | null; autoSignIn?: number;
  /** The sign-in method the automatic start asks for ("api-key"); the provider's own default without it. */
  autoSignInMethod?: string | undefined;
  /** Replaces the direct sign-out, for a provider with several accounts (it asks which account and how). */
  onSignOut?: (() => void) | undefined;
  /** The surface around it has its own way out of a running sign-in (the add-account dialog). */
  hideCancel?: boolean;
}) {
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
  // Keyed by the link, so another flow's link never reads as copied or failed.
  const copy = useCopyFeedback();
  const [browserBlocked, setBrowserBlocked] = useState(false);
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
  useEffect(() => { if (autoSignIn > 0) void start(autoSignInMethod); }, [autoSignIn]); // eslint-disable-line react-hooks/exhaustive-deps -- start sign-in once per finished install this window started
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
  const failure = flow?.failure;
  const failedText = failure?.reason === "duplicate_account" ? tr("providers.auth.duplicate", { account: failure.alias ?? failure.instanceId }) : flow?.message ?? tr("providers.auth.failed");
  let body;
  // Signed in, account still loading: only while the re-probe runs. A probe that then reports signed out falls through to
  // Sign in, and one that cannot tell the account falls through to the signed-in row.
  if (flow?.phase === "verifying" || (flow?.phase === "succeeded" && a.status !== "authenticated" && isProbeChecking(e.probe))) {
    // Checking the account the browser step signed in: a running check can still be cancelled (the way back out).
    const cancellable = !hideCancel && flow.phase === "verifying" && flow.flowId;
    body = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div role="status" aria-live="polite" style={text(15, INK, 600)}>{tr(flow.phase === "verifying" ? "providers.auth.checking" : "providers.auth.confirming")}</div>
        {cancellable ? <div style={{ alignItems: "center", display: "flex", gap: 8 }}><Button disabled={act.busy !== null} onClick={() => void act.run("cancel", () => call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId ?? "" }))}>{tr("providers.action.cancel")}</Button></div> : null}
      </div>
    );
  } else if (waiting) {
    const methods = flow.methods ?? [];
    const step = flow.interaction ?? null;
    const cancel = hideCancel ? null : <Button onClick={() => { setSecrets({}); setTerminalLine(""); void act.run("cancel", () => call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId ?? "" })); }}>{tr("providers.action.cancel")}</Button>;
    const respond = (interactionId: string, response: unknown) => call("providerAuth.respond", { instanceId: e.instanceId, flowId: flow.flowId ?? "", interactionId, response });
    const signInUrl = flowSignInUrl(flow);
    // The page printed, copied and named by a failed copy: a device code belongs to its own step's page.
    const link = step?.type === "deviceCode" ? step.url : signInUrl;
    const pageOpened = flow.flowId !== null && openedFlowIds.has(flow.flowId);
    let heading = flow.phase === "starting" && !flow.authorizationUrl ? tr("providers.auth.starting") : tr("providers.auth.finishInBrowser");
    let detail: ReactNode = <div style={text(13, MUTED)}>{flow.message ?? (pageOpened ? tr("providers.auth.pageOpened") : tr("providers.auth.openPage"))}</div>;
    let actions: ReactNode = (
      <>
        {signInUrl ? <Button primary onClick={() => { if (flow.flowId) markOpened(flow.flowId); openAuthLink(signInUrl); }}>{pageOpened ? tr("providers.auth.openBrowserAgain") : tr("providers.auth.openBrowser")}</Button> : null}
        {signInUrl ? <Button onClick={() => copy.copy(signInUrl, signInUrl)}>{tr(copy.copied === signInUrl ? "providers.action.copied" : "providers.auth.copyLink")}</Button> : null}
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
          <Button onClick={() => copy.copy(step.url, step.url)}>{tr(copy.copied === step.url ? "providers.action.copied" : "providers.auth.copyLink")}</Button>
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
    const showLink = link !== null && !needsConsent(flow);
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
        {showLink ? <code style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", userSelect: "text", minWidth: 0, maxWidth: "100%" }}>{link}</code> : null}
        {detail}
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>{actions}</div>
        {/* The link itself is printed above, ready to select. */}
        <ErrorLine error={showLink && copy.failed === link ? tr("providers.action.copyFailed") : null} />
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
          {failed ? <div style={text(13, MUTED)}>{failedText}</div> : null}
        </Row>
        {canAuth && flow.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}
      </div>
    );
  } else if (a.status === "authenticated" || (a.status === "unknown" && flow?.phase === "succeeded")) {
    const who = [a.email ? maskEmail(a.email) : null, a.label].filter(Boolean).join(" · ") || tr("providers.auth.signedIn");
    const showAlts = Boolean(act.error || flow?.phase === "failed" || flow?.phase === "cancelled");
    body = (<div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <Row label={tr("providers.auth.signedInAs")} actions={<>{canAuth ? <Button onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.changeAccount")}</Button> : null}{a.canLogout ? <Button onClick={onSignOut ?? (() => void act.run("logout", () => call("providerAuth.logout", { instanceId: e.instanceId })))} disabled={act.busy !== null}>{tr("providers.auth.signOut")}</Button> : null}</>}>{who}{flow?.phase === "failed" ? <div style={text(13, MUTED)}>{failedText}</div> : null}</Row>
      {showAlts && canAuth && flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}
    </div>);
  } else if (a.action) {
    body = <Row label={tr("providers.auth.account")} actions={<Button primary onClick={() => void acceptUrl()} disabled={act.busy !== null}>{tr("providers.auth.continue")}</Button>}>{tr("providers.auth.notSignedIn")}</Row>;
  } else if (e.driver === "aside" && (!canAuth || a.status === "unknown" || a.status === "unauthenticated")) {
    body = (
      <Row label={tr("providers.auth.account")}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span>{tr("providers.aside.usesCliOrToken")}</span>
          {e.probe.message ? <span style={text(12, MUTED)}>{localizeHostError(e.probe.message)}</span> : null}
        </div>
      </Row>
    );
  } else if (a.status === "unauthenticated") {
    body = <div style={{ display: "flex", flexDirection: "column", gap: 6 }}><Row label={tr("providers.auth.account")} actions={canAuth ? <Button primary onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.signIn")}</Button> : null}>{tr("providers.auth.notSignedIn")}</Row>{canAuth && flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}</div>;
  } else if (a.status === "unknown" && canAuth && e.enabled && e.probe.installed && e.probe.status !== "error" && e.probe.status !== "disabled") {
    body = <div style={{ display: "flex", flexDirection: "column", gap: 6 }}><Row label={tr("providers.auth.account")} actions={<Button primary onClick={() => void start()} disabled={act.busy !== null}>{tr("providers.auth.signIn")}</Button>}>{e.probe.message ?? tr("providers.auth.notSignedIn")}</Row>{flow?.methods ? <FailedAuthAlternatives methods={flow.methods} busy={act.busy !== null} onSelect={(id) => void start(id)} /> : null}</div>;
  } else {
    const routed = routedVia(e);
    body = <Row label={tr("providers.auth.account")}>{routed ? tr("providers.auth.routedNoSignIn", { endpoint: routed }) : e.driver === "omo" ? tr("providers.auth.usesOmo") : tr("providers.auth.usesOwn")}</Row>;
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
