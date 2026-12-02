// One provider, as plain sections (boards 1PBB-2 list+detail, 1Q0P-2 sign-in, 2LET-2 cloud opt-in, 2LEU-2 repair /
// install / another account). Every action is a provider command on the approved wire (docs/part2/provider-wire.md);
// what the wire cannot do yet is not offered.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { confirmDialog } from "@v1/surfaces";
import type { ServerProviderEntry } from "./wire.ts";
import { PROVIDER_LIFECYCLE_CAPABILITIES, type UnservedProviderLifecycleMethod } from "./hostProviderPort.ts";
import { useAction, useProviderCall, useProviderEntries } from "./context.tsx";
import { CLOUD, CLOUD_LATER, DRIVERS } from "./catalogMeta.ts";
import { SEPARATE_ACCOUNT_DRIVERS, routedVia, headerLine, maskEmail, nextInstanceId, providerState, readyNote, title, titleParts, iconOf } from "./view.ts";
import { Button, Chevron, DotMark, ErrorLine, FAINT, INK, LinkButton, Logo, MUTED, Plus, Row, Section, Toggle, text } from "./ui.tsx";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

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
  const webT = useWebT();
  const call = useProviderCall();
  const entries = useProviderEntries() ?? [];
  const act = useAction();
  const state = providerState(e);
  const t = titleParts(e);
  const [details, setDetails] = useState(false);
  useEffect(() => { setDetails(false); act.setError(null); }, [e.instanceId]); // eslint-disable-line react-hooks/exhaustive-deps -- reset per-instance details and error only when switching instanceId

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
    const kind = e.driver === "acpRegistry" ? "agent" : "account";
    const confirmed = await confirmDialog(
      `Delete ${title(e)}?\nThis removes this ${kind}'s settings and stored credentials from GOAT.`,
      { variant: "destructive", initialFocus: "cancel" },
    );
    if (!confirmed) return;
    await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId: e.instanceId });
    if (onDeleted) onDeleted(e.instanceId);
    else onKeptOff(e.instanceId, false);
  });
  const refresh = () => act.run("refresh", async () => { await call("server.refreshProviders", { instanceId: e.instanceId }); });
  const addAccount = () => act.run("account", async () => {
    const instanceId = nextInstanceId(entries, e.driver);
    const n = entries.filter((x) => x.driver === e.driver).length + 1;
    await call("goat2.setProviderInstance", { instanceId, driver: e.driver, enabled: true, displayName: `Account ${n}` });
    onKeptOff(instanceId, false);
    onSelect(instanceId);
  });
  const install = () => act.run("install", () => call("providerInstall.start", { instanceId: e.instanceId }));
  const cancelInstall = () => act.run("install-cancel", () => call("providerInstall.cancel", { instanceId: e.instanceId, operationId: e.install?.operationId ?? "" }));

  return (
    <div data-provider-detail={e.instanceId} style={{ display: "flex", flexDirection: "column", maxWidth: 720, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 12, paddingBottom: 6 }}>
        <Logo icon={iconOf(e)} tile={36} />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...text(18, INK, 600) }}>{t.name}{t.account ? <span style={{ color: FAINT }}> · {t.account}</span> : null}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <DotMark dot={state.dot} />
            <span data-provider-state="" style={text(12, MUTED)}>{headerLine(e, now)}</span>
          </div>
        </div>
        <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 8 }}>
          <span style={text(12, MUTED)}>{e.enabled ? "On" : "Off"}</span>
          <Toggle on={e.enabled} label={`${t.name} on`} disabled={act.busy === "toggle" || removing} onChange={(on) => void setEnabled(on)} />
          <Button actionId="check" disabled={act.busy !== null} onClick={() => void refresh()}>
            <RefreshIcon />
            {checking ? "Checking\u2026" : "Check"}
          </Button>
          {isDeletable ? (
            <Button danger actionId="delete" disabled={act.busy !== null} onClick={() => void deleteInstance()}>
              <TrashIcon />
              {deleting ? "Deleting\u2026" : e.driver === "acpRegistry" ? "Delete agent" : "Delete account"}
            </Button>
          ) : (
            <Button danger actionId="remove" disabled={act.busy !== null} onClick={() => void remove()}>
              <TrashIcon />
              {act.busy === "remove" ? "Removing\u2026" : "Remove"}
            </Button>
          )}
        </div>
      </div>
      <ErrorLine error={act.error} />
      <Banner e={e} />
      {readyNote(e) ? <div data-provider-note="" style={{ marginTop: 10, ...text(13, MUTED) }}>{readyNote(e)}</div> : null}
      {state.need === "repair" && !state.busy ? <RepairCard e={e} onReinstall={e.setup?.canInstall ? install : null} busy={act.busy === "install"} /> : null}
      {state.need === "install" && !state.busy && e.enabled ? <InstallCard e={e} onInstall={e.setup?.canInstall ? install : null} busy={act.busy === "install"} /> : null}
      {e.install && (INSTALLING.has(e.install.phase) || e.install.phase === "failed") ? <InstallProgress e={e} onCancel={cancelInstall} onRetry={install} /> : null}
      <AccountSection e={e} onAddAccount={e.driver === "acpRegistry" ? null : addAccount} />
      <UsageSection e={e} now={now} />
      <ModelsSection key={e.instanceId} e={e} />
      <Section title="Runs on">
        <Row label={webT("settings.providers.thisMachine")}>
          <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <DotMark dot={state.dot === "green" ? "green" : e.probe.installed ? "green" : "grey"} />
            <span>{state.dot === "green" ? "Online" : e.probe.installed ? `Installed${e.probe.version ? ` · v${e.probe.version}` : ""}` : "Not installed"}</span>
          </span>
        </Row>
      </Section>
      {DRIVERS[e.driver]?.cloud ? <CloudSection cloud={DRIVERS[e.driver]!.cloud!} /> : null}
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
  const s = providerState(e);
  if (s.need !== "sign-in" || !e.enabled) return null;
  // A host message that sends the user to provider settings (v1 ACP probes: 'Sign in in provider settings using "…"')
  // is shown here, on that page, above the Sign in button: it adds nothing, so the board's sentence stands instead.
  const hostWhy = e.probe.message && e.probe.message !== "Not signed in" && !/provider settings/i.test(e.probe.message) ? e.probe.message : null;
  const why = e.probe.auth.action?.message ?? hostWhy
    ?? `Sign in so GOAT can run ${titleParts(e).name}.`;
  return (
    <div style={{ alignItems: "center", backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)", borderRadius: 10, display: "flex", gap: 10, marginTop: 10, paddingBlock: 12, paddingInline: 14 }}>
      <DotMark dot="blue" />
      <span style={text(13)}>{why}</span>
    </div>
  );
}

/** Board 2LEU-2: the provider cannot start. */
function RepairCard({ e, onReinstall, busy }: { e: ServerProviderEntry; onReinstall: (() => void) | null; busy: boolean }) {
  const webT = useWebT();
  const [open, setOpen] = useState(false);
  const name = titleParts(e).name;
  return (
    <div role="group" aria-label="Needs repair" style={{ borderRadius: 10, boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{name} can’t start{e.probe.message ? ": " + lower(e.probe.message) : "."}</div>
      <div style={text(13, MUTED)}>{onReinstall ? "Reinstalling keeps your settings and account. It takes about a minute." : webT("settings.providers.reinstallOnMachine", { name })}</div>
      {onReinstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onReinstall} disabled={busy}>Reinstall</Button></div> : null}
      {e.probe.message ? (
        <>
          <LinkButton onClick={() => setOpen((o) => !o)} expanded={open}><Chevron open={open} /><span style={text(12, MUTED, 500)}>Show what failed</span></LinkButton>
          {open ? <pre style={{ margin: 0, whiteSpace: "pre-wrap", ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace" }}>{e.probe.message}</pre> : null}
        </>
      ) : null}
    </div>
  );
}

const lower = (s: string) => { const t = s.replace(/\.$/, ""); return t.charAt(0).toLowerCase() + t.slice(1) + "."; };

function InstallCard({ e, onInstall, busy }: { e: ServerProviderEntry; onInstall: (() => void) | null; busy: boolean }) {
  const webT = useWebT();
  const name = titleParts(e).name;
  return (
    <div role="group" aria-label="Not installed" style={{ borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{webT("settings.providers.notInstalledOnMachine", { name })}</div>
      <div style={text(13, MUTED)}>{onInstall ? `GOAT installs ${name} for you. It takes about a minute.` : `Install ${name}, then check again.`}</div>
      {onInstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onInstall} disabled={busy}>Install</Button></div> : null}
    </div>
  );
}

function InstallProgress({ e, onCancel, onRetry }: { e: ServerProviderEntry; onCancel: () => void; onRetry: () => void }) {
  const i = e.install!;
  const name = titleParts(e).name;
  const pct = i.totalBytes ? Math.min(100, Math.round((i.downloadedBytes / i.totalBytes) * 100)) : null;
  const verb = i.phase === "downloading" ? "Downloading" : i.phase === "extracting" ? "Unpacking" : i.phase === "verifying" ? "Checking" : "Install failed";
  const reinstall = e.probe.installed;
  return (
    <Section title={i.phase === "failed" ? "Install" : reinstall ? "Reinstalling" : "Installing"}>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <div style={text(13)}>{i.phase === "failed" ? (i.message ?? `Installing ${name} failed.`) : `${verb} ${name}${i.version ? " " + i.version : ""}\u2026${pct === null ? "" : ` ${pct}%`}`}</div>
        {i.phase !== "failed" ? (
          <div role="progressbar" aria-valuenow={pct ?? undefined} aria-valuemin={0} aria-valuemax={100} style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4 }}>
            <div style={{ backgroundColor: INK, borderRadius: 99, height: 4, width: `${pct ?? 0}%` }} />
          </div>
        ) : null}
        <div style={{ display: "flex" }}>{i.phase === "failed" ? <Button onClick={onRetry}>Retry</Button> : <Button onClick={onCancel}>Cancel</Button>}</div>
      </div>
    </Section>
  );
}

function AccountSection({ e, onAddAccount }: { e: ServerProviderEntry; onAddAccount: (() => void) | null }) {
  const call = useProviderCall();
  const act = useAction();
  const a = e.probe.auth;
  const flow = e.authFlow;
  const [other, setOther] = useState(false);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [terminalLine, setTerminalLine] = useState("");
  // Typed values belong to one instance, flow and step: any change (another provider, a new or cancelled flow) clears them.
  const stepKey = `${e.instanceId}/${flow?.flowId ?? ""}/${flow?.interaction?.id ?? ""}/${flow?.phase ?? ""}`;
  useEffect(() => { setSecrets({}); setTerminalLine(""); setOther(false); }, [stepKey]);
  // Flows this window started, and the ones whose sign-in page it already opened: a host may send the link after the
  // start reply (phase starting, then waiting with authorizationUrl in a providers frame), so it opens once on arrival.
  const started = useRef(new Set<string>());
  const opened = useRef(new Set<string>());
  const needsConsent = (st: { interaction?: { type: string; requiresConsent?: boolean } | null } | null | undefined) =>
    st?.interaction?.type === "browser" && st.interaction.requiresConsent === true;
  const openOnce = (flowId: string | null, url: string | null | undefined) => {
    if (!flowId || !url || opened.current.has(flowId)) return;
    opened.current.add(flowId);
    openUrl(url);
  };
  const start = (methodId?: string) => act.run("start", async () => {
    // One flow per instance: another way to sign in replaces the running one (v1 cancels, then starts).
    if (flow && flow.flowId && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying")) {
      await call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId });
    }
    const r = await call<{ flowId?: string | null; authorizationUrl?: string | null; interaction?: { type: string; requiresConsent?: boolean } | null }>("providerAuth.start", { instanceId: e.instanceId, ...(methodId ? { methodId } : {}) });
    if (r?.flowId) started.current.add(r.flowId);
    // A step that asks for consent opens nothing until the person chooses Allow.
    if (!needsConsent(r)) openOnce(r?.flowId ?? null, r?.authorizationUrl);
  });
  useEffect(() => {
    if (flow?.flowId && started.current.has(flow.flowId) && flow.phase === "waiting" && !needsConsent(flow)) openOnce(flow.flowId, flow.authorizationUrl);
  }, [flow?.flowId, flow?.phase, flow?.authorizationUrl, flow?.interaction]); // eslint-disable-line react-hooks/exhaustive-deps -- open authorization URL once on flow state transitions without depending on openOnce identity
  const acceptUrl = () => act.run("accept", async () => {
    const action = a.action!;
    const r = await call<{ accepted: boolean }>("server.acceptAcpRegistryUrlAuth", { instanceId: e.instanceId, elicitationId: action.elicitationId });
    if (!r?.accepted) throw new Error("This sign-in link is no longer valid. Check again to get a new one.");
    openUrl(action.url);
  });
  const waiting = flow && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying");
  const canAuth = e.setup?.canAuthenticate !== false;
  let body;
  if (waiting) {
    const methods = flow.methods ?? [];
    const step = flow.interaction ?? null;
    const cancel = <Button onClick={() => { setSecrets({}); setTerminalLine(""); void act.run("cancel", () => call("providerAuth.cancel", { instanceId: e.instanceId, flowId: flow.flowId ?? "" })); }}>Cancel</Button>;
    const respond = (interactionId: string, response: unknown) => call("providerAuth.respond", { instanceId: e.instanceId, flowId: flow.flowId ?? "", interactionId, response });
    const signInUrl = flow.authorizationUrl ?? (step?.type === "browser" ? step.url : null);
    const pageOpened = flow.flowId !== null && opened.current.has(flow.flowId);
    let heading = flow.phase === "verifying" ? "Checking your sign-in\u2026" : flow.phase === "starting" && !flow.authorizationUrl ? "Starting sign-in\u2026" : "Finish signing in in your browser.";
    let detail: ReactNode = <div style={text(13, MUTED)}>{flow.message ?? (pageOpened ? "We opened the sign-in page. When you approve there, this updates by itself." : "Open the sign-in page. When you approve there, this updates by itself.")}</div>;
    let actions: ReactNode = (
      <>
        {signInUrl ? <Button primary onClick={() => { if (flow.flowId) opened.current.add(flow.flowId); openUrl(signInUrl); }}>{pageOpened ? "Open browser again" : "Open browser"}</Button> : null}
        {signInUrl ? <Button onClick={() => void navigator.clipboard?.writeText(signInUrl)}>Copy sign-in link</Button> : null}
        {cancel}
      </>
    );
    if (step?.type === "browser" && step.requiresConsent && flow.phase !== "verifying") {
      // v1 browser interaction with consent: the person allows or declines before the provider opens the page.
      heading = `Allow ${titleParts(e).name} to open its sign-in page?`;
      detail = <div style={text(13, MUTED)}>{flow.message ?? "It opens in your browser. Nothing is shared until you approve there."}</div>;
      actions = (
        <>
          <Button primary disabled={act.busy !== null} onClick={() => void act.run("consent", async () => { await respond(step.id, { type: "browser", action: "accept" }); openUrl(step.url); })}>Allow</Button>
          <Button disabled={act.busy !== null} onClick={() => void act.run("consent", () => respond(step.id, { type: "browser", action: "decline" }))}>Decline</Button>
          {cancel}
        </>
      );
    }
    if (step?.type === "credentials" && flow.phase !== "verifying") {
      heading = "Enter your credentials.";
      detail = <Credentials fields={step.fields} values={secrets} onChange={setSecrets} />;
      actions = (
        <>
          <Button primary disabled={act.busy !== null || step.fields.some((f) => !(secrets[f.name] ?? "").trim())}
            onClick={() => void act.run("respond", async () => {
              const values = Object.fromEntries(step.fields.map((f) => [f.name, secrets[f.name] ?? ""]));
              setSecrets({});
              await respond(step.id, { type: "credentials", values });
            })}>Sign in</Button>
          {cancel}
        </>
      );
    } else if (step?.type === "deviceCode") {
      heading = "Enter this code on the sign-in page.";
      detail = <div style={{ ...text(18, INK, 600), letterSpacing: "0.08em", fontFamily: "ui-monospace, Menlo, monospace" }}>{step.userCode}</div>;
      actions = (
        <>
          <Button primary onClick={() => openUrl(step.url)}>Open sign-in page</Button>
          <Button onClick={() => void navigator.clipboard?.writeText(step.userCode)}>Copy code</Button>
          {cancel}
        </>
      );
    } else if (step?.type === "terminal") {
      // Input goes to the provider's sign-in terminal once, with Enter; it may be a secret, so it is masked and not kept.
      const sendLine = () => { const data = terminalLine + "\r"; setTerminalLine(""); void act.run("terminal", () => respond(step.id, { type: "terminal", data })); };
      heading = "Finish signing in in the provider\u2019s terminal.";
      detail = <pre style={{ margin: 0, maxHeight: 160, overflow: "auto", whiteSpace: "pre-wrap", ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace" }}>{step.output}</pre>;
      actions = (
        <>
          <input aria-label="Type into the sign-in terminal" type="password" autoComplete="off" value={terminalLine} placeholder="Type, then Send"
            onChange={(ev) => setTerminalLine(ev.target.value)}
            onKeyDown={(ev) => { if (isImeComposingEvent(ev)) return; if (ev.key === "Enter") { ev.preventDefault(); sendLine(); } }}
            style={{ all: "unset", boxSizing: "border-box", flex: "1 1 0%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
          <Button disabled={act.busy !== null} onClick={sendLine}>Send</Button>
          {cancel}
        </>
      );
    }
    const showCallbackNotice = step?.type === "browser" && step.acceptsCallback === true && flow.phase !== "verifying";
    body = (
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div style={text(15, INK, 600)}>{heading}</div>
        {detail}
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>{actions}</div>
        {showCallbackNotice ? (
          <div data-lifecycle-method="providerAuth.complete" style={text(12, MUTED)}>
            {PROVIDER_LIFECYCLE_CAPABILITIES["providerAuth.complete"].reason}
          </div>
        ) : null}
        {flow.expiresAt ? <div style={text(12, FAINT)}>The link stops working at {clockTime(flow.expiresAt)}. If it does, start again here.</div> : null}
        {methods.length > 0 ? (
          <>
            <LinkButton onClick={() => setOther((o) => !o)} expanded={other}>
              <Chevron open={other} /><span style={text(13, MUTED, 500)}>Use another way to sign in</span>
              <span style={text(12, FAINT)}>{methods.map((m) => m.name).join(" · ")}</span>
            </LinkButton>
            {other ? <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>{methods.map((m) => <Button key={m.id} onClick={() => void start(m.id)}>{m.name}</Button>)}</div> : null}
          </>
        ) : null}
      </div>
    );
  } else if (a.status === "authenticated") {
    const who = [a.email ? maskEmail(a.email) : null, a.label].filter(Boolean).join(" · ") || "Signed in";
    body = (
      <Row label="Signed in as" actions={<>
        {canAuth ? <Button onClick={() => void start()} disabled={act.busy !== null}>Change account</Button> : null}
        {a.canLogout ? <Button onClick={() => void act.run("logout", () => call("providerAuth.logout", { instanceId: e.instanceId }))} disabled={act.busy !== null}>Sign out</Button> : null}
      </>}>{who}</Row>
    );
  } else if (a.action) {
    body = <Row label="Account" actions={<Button primary onClick={() => void acceptUrl()} disabled={act.busy !== null}>Continue authentication</Button>}>Not signed in</Row>;
  } else if (a.status === "unauthenticated") {
    body = <Row label="Account" actions={canAuth ? <Button primary onClick={() => void start()} disabled={act.busy !== null}>Sign in</Button> : null}>{flow?.phase === "failed" ? (flow.message ?? "Sign-in failed.") : "Not signed in"}</Row>;
  } else {
    const routed = routedVia(e);
    body = <Row label="Account">{routed ? `Routed through ${routed} · no sign-in needed` : e.driver === "omo" ? "Uses your Pi sign-in" : "Uses its own sign-in"}</Row>;
  }
  return (
    <Section title="Account">
      {body}
      <ErrorLine error={act.error} />
      {onAddAccount ? (
        <div style={{ alignItems: "center", display: "flex", gap: 8, paddingTop: 4 }}>
          {SEPARATE_ACCOUNT_DRIVERS.has(e.driver) ? (
            <>
              <LinkButton onClick={onAddAccount}><Plus /><span style={text(13, INK, 500)}>Add another account</span></LinkButton>
              <span style={text(12, FAINT)}>Each account keeps its own sign-in and limits.</span>
            </>
          ) : (
            <>
              <LinkButton disabled><Plus /><span style={text(13, INK, 500)}>Add another account</span></LinkButton>
              <span style={text(12, FAINT)}>Separate {titleParts(e).name} accounts come with a later GOAT 2 update.</span>
            </>
          )}
        </div>
      ) : null}
    </Section>
  );
}

/** A credentials step (v1 ProviderAuthInteraction credentials): secret fields are password inputs; values live only in
 * this component until they are sent once with provider_auth_respond. */
function Credentials({ fields, values, onChange }: {
  fields: ReadonlyArray<{ name: string; label: string; secret: boolean }>; values: Record<string, string>; onChange: (v: Record<string, string>) => void;
}) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      {fields.map((f) => (
        <Row key={f.name} label={f.label}>
          <input aria-label={f.label} type={f.secret ? "password" : "text"} autoComplete="off" value={values[f.name] ?? ""}
            onChange={(ev) => onChange({ ...values, [f.name]: ev.target.value })}
            style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
        </Row>
      ))}
    </div>
  );
}

function validIsoTime(value: string | undefined): string | null {
  return typeof value === "string" && Number.isFinite(Date.parse(value)) ? value : null;
}

function formatResetCountdown(deltaMs: number): string {
  if (deltaMs < 60_000) return "Resets momentarily";
  const totalMins = Math.round(deltaMs / 60_000);
  if (totalMins < 60) return `Resets in ${totalMins}m`;
  const totalHours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (totalHours < 24) return mins > 0 ? `Resets in ${totalHours}h ${mins}m` : `Resets in ${totalHours}h`;
  const days = Math.floor(totalHours / 24);
  const hours = totalHours % 24;
  return hours > 0 ? `Resets in ${days}d ${hours}h` : `Resets in ${days}d`;
}

function formatUsageResetNote(resetMs: number | null, now: number, stale: boolean): string | null {
  if (resetMs === null) return stale ? "Stale" : null;
  const resetText = resetMs <= now ? "Resetting" : formatResetCountdown(resetMs - now);
  return stale ? `Stale · ${resetText}` : resetText;
}

export function UsageSection({ e, now }: { e: ServerProviderEntry; now: number }) {
  const usage = e.usage;
  if (!usage) return null;
  const checkedAt = validIsoTime(usage.checkedAt);

  if (usage.status === "unavailable") {
    return (
      <Section title="Usage">
        <Row label="Limits">
          <span style={text(13, MUTED)}>Usage limits unavailable</span>
        </Row>
        {checkedAt ? <div style={text(12, FAINT)}>As of {clockTime(checkedAt)}</div> : null}
      </Section>
    );
  }

  if (!Array.isArray(usage.windows) || usage.windows.length === 0) return null;
  const isStale = usage.status === "stale";

  return (
    <Section title="Usage">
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
                <span style={text(13, dimmed ? MUTED : INK, 500)}>{leftPercent}% left</span>
                {resetNote ? <span style={text(12, FAINT)}>{resetNote}</span> : null}
              </div>
              <div
                role="progressbar"
                aria-label={`${w.label} remaining`}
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
      {checkedAt ? <div style={text(12, FAINT)}>As of {clockTime(checkedAt)}</div> : null}
    </Section>
  );
}

function ModelsSection({ e }: { e: ServerProviderEntry }) {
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
      {refreshing ? "Refreshing\u2026" : "Refresh models"}
    </Button>
  ) : null;
  if (models.length === 0) {
    return (
      <Section title="Models">
        <Row label="Available" actions={refreshAction}>
          {e.probe.installed ? "No models reported yet." : "Shown once it is installed."}
        </Row>
        <ErrorLine error={act.error} />
      </Section>
    );
  }
  const def = models.find((m) => m.isDefault) ?? models[0];
  const names = models.map((m) => m.name);
  const shown = names.slice(0, 3).join(", ");
  return (
    <Section title="Models">
      {def ? <Row label="Default" actions={refreshAction}>{def.name}</Row> : null}
      <Row label="Available">{names.length > 3 ? `${shown} and ${names.length - 3} more` : shown}</Row>
      <ErrorLine error={act.error} />
    </Section>
  );
}

function DisabledLifecycleButton({ method, children }: { method: UnservedProviderLifecycleMethod; children: ReactNode }) {
  return (
    <button
      type="button"
      disabled
      aria-disabled="true"
      data-lifecycle-method={method}
      style={{
        all: "unset",
        boxSizing: "border-box",
        display: "flex",
        alignItems: "center",
        gap: 6,
        height: 28,
        paddingInline: 12,
        borderRadius: 8,
        cursor: "default",
        opacity: 0.5,
        flexShrink: 0,
        color: INK,
        boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
      }}
    >
      <span style={{ ...text(13, INK, 500), display: "inline-flex", alignItems: "center", gap: 6, lineHeight: "16px", whiteSpace: "nowrap" }}>
        {children}
      </span>
    </button>
  );
}

/** Board 2LET-2: the cloud counterpart, off; GOAT 2 runs cloud work in a later part. */
function CloudSection({ cloud }: { cloud: string }) {
  const c = CLOUD[cloud]!;
  return (
    <Section title="Also run in the cloud">
      <div style={{ alignItems: "start", borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", gap: 12, padding: 14 }}>
        <Logo icon={{ driver: cloud }} tile={32} />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
          <div style={text(14, INK, 600)}>{c.label}</div>
          <div style={text(13, MUTED)}>{c.blurbOptIn}</div>
          <div style={text(12, FAINT)}>Off · nothing is sent to the cloud until you turn this on. {CLOUD_LATER}</div>
        </div>
        <Toggle on={false} disabled label={`${c.label} on`} title={CLOUD_LATER} />
      </div>
    </Section>
  );
}

const ANTIGRAVITY_AUTH_MODES: ReadonlyArray<readonly [string, string]> = [
  ["oauth-personal", "Google account"],
  ["oauth-business", "Gemini Enterprise"],
  ["gemini-api-key", "Gemini API key"],
  ["agent-platform", "Agent Platform"],
];

const ACP_DISTRIBUTIONS: ReadonlyArray<readonly [string, string]> = [
  ["auto", "Auto"],
  ["binary", "Binary"],
  ["npx", "npx"],
  ["uvx", "uvx"],
];

/** Match GOAT v1 `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN` (`100_000..=1_000_000`). */
const CLAUDE_AUTO_COMPACT_WINDOW_PATTERN = /^(?:[1-9]\d{5}|1000000)$/;

export function validateAutoCompactWindow(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return CLAUDE_AUTO_COMPACT_WINDOW_PATTERN.test(trimmed)
    ? null
    : "Enter an integer between 100000 and 1000000 tokens.";
}

/** Validate OpenCode external `serverUrl` (`http://` or `https://`, no embedded credentials). */
export function validateOpenCodeServerUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/[\r\n\0\s]/.test(trimmed)) {
    return "Enter a valid http:// or https:// URL.";
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return "Server URL must start with http:// or https://.";
    }
    if (parsed.username || parsed.password) {
      return "Do not include credentials in the URL; use Server password instead.";
    }
    return null;
  } catch {
    return "Enter a valid http:// or https:// URL.";
  }
}

function DetailsRow({ e, open, onToggle }: { e: ServerProviderEntry; open: boolean; onToggle: () => void }) {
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
  useEffect(() => setName(e.displayName ?? ""), [e.displayName, e.instanceId]);
  // Only adopt a reported Antigravity auth mode when the probe reports one; when signed out
  // (`auth.type === undefined`), keep the user's selected mode (e.g. `oauth-business`) intact.
  useEffect(() => {
    const t = e.probe.auth.type;
    if (t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t)) setAgyMethod(t);
  }, [e.probe.auth.type]);
  useEffect(() => {
    const t = e.probe.auth.type;
    setAgyMethod(t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t) ? t : "oauth-personal");
    setProgram(""); setLaunchArgs(""); setAutoCompactWindow(""); setAutoCompactError(null);
    setOpencodeServerUrl(""); setOpencodeServerUrlError(null); setOpencodeServerPassword("");
    setHome(""); setShadowHome("");
    setAgyApiKey(""); setAgyGcpProject(""); setAgyGcpLocation("");
    setAcpCommandPath(""); setAcpCommandArgs(""); setAcpAuthMethodId(""); setAcpDistribution("auto");
    setVarName(""); setVarValue("");
  }, [e.instanceId]); // eslint-disable-line react-hooks/exhaustive-deps -- reset form draft state only when switching provider instanceId
  const config = e.config ?? [];
  const variables = e.environment ?? [];
  const homeKey = HOME_KEYS[e.driver];
  const customHome = homeKey ? config.includes(homeKey) : false;
  const isClaude = e.driver === "claudeAgent";
  const isOpencode = e.driver === "opencode";
  const isCodexExtra = e.driver === "codex" && e.instanceId !== e.driver;
  const isAntigravity = e.driver === "antigravity";
  const isAcp = e.driver === "acpRegistry";
  const showMiniMaxQuota = isAcp && (e.acpAgentId === "minimax-code" || config.includes("source") || config.includes("readMiniMaxCodeQuota"));
  // Board 1PBB-2 / principle 5: the collapsed row prints what is inside.
  const summary = [
    e.probe.binaryPath ? `Program ${e.probe.binaryPath}` : null,
    config.includes("launchArgs") ? "custom args" : null,
    config.includes("autoCompactWindow") ? "auto-compact" : null,
    config.includes("serverUrl") ? "external server" : null,
    variables.length ? `${variables.length} variable${variables.length === 1 ? "" : "s"}` : null,
    customHome ? "custom home" : null,
    config.includes("shadowHomePath") ? "shadow home" : null,
    `id ${e.instanceId}`,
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
    boxSizing: "border-box" as const, height: 28, paddingInline: 8, borderRadius: 8, border: "1px solid var(--goat2-input-border, #DFDFDF)",
    backgroundColor: "var(--goat2-surface, #FFFFFF)", opacity: act.busy !== null ? 0.6 : 1, ...text(13),
  };
  const showAgyApiKey = agyMethod === "gemini-api-key" || agyMethod === "agent-platform" || config.includes("apiKey");
  const showAgyGcp = agyMethod === "oauth-business" || agyMethod === "agent-platform" || config.includes("gcpProject") || config.includes("gcpLocation");
  const installRunning = Boolean(e.install && INSTALLING.has(e.install.phase));
  const canReinstall = e.probe.installed && e.setup?.canInstall === true && !installRunning;
  const showManagedCliRemove = !isAcp && (e.install?.canRemove === true || e.install?.source === "managed");
  const updateCapability = PROVIDER_LIFECYCLE_CAPABILITIES["server.updateProvider"];
  const acpBinaryCapability = PROVIDER_LIFECYCLE_CAPABILITIES["server.uninstallAcpRegistryManagedBinary"];
  const removeCliCapability = PROVIDER_LIFECYCLE_CAPABILITIES["providerInstall.remove"];
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingBlock: 16 }}>
      <LinkButton onClick={onToggle} expanded={open}>
        {/* A long program path wraps the summary, never the label. */}
        <Chevron open={open} /><span style={{ ...text(13, INK, 500), flexShrink: 0, whiteSpace: "nowrap" }}>Details</span><span style={{ ...text(12, FAINT), minWidth: 0, overflowWrap: "anywhere" }}>{summary}</span>
      </LinkButton>
      {open ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingLeft: 22 }}>
          <Row label="Program" actions={config.includes("binaryPath")
            ? <Button onClick={() => void patch("program-clear", { config: { binaryPath: null } })} disabled={act.busy !== null}>Use the default</Button>
            : <Button onClick={() => void patch("program", { config: { binaryPath: program.trim() } }).then((ok) => { if (ok) setProgram(""); })} disabled={act.busy !== null || !program.trim()}>Set</Button>}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.binaryPath ?? "Not found"}{config.includes("binaryPath") ? <span style={{ color: FAINT }}> · set here</span> : null}</span>
              {!config.includes("binaryPath") ? field("Program path", program, setProgram, "/path/to/program or ~/...") : null}
            </div>
          </Row>
          <Row label="Launch arguments" actions={config.includes("launchArgs")
            ? <Button onClick={() => void patch("launch-args-clear", { config: { launchArgs: null } })} disabled={act.busy !== null}>Use the default</Button>
            : <Button onClick={() => void patch("launch-args", { config: { launchArgs: launchArgs.trim() } }).then((ok) => { if (ok) setLaunchArgs(""); })} disabled={act.busy !== null || !launchArgs.trim()}>Set</Button>}>
            {config.includes("launchArgs") ? "Custom launch arguments set" : field("Launch arguments", launchArgs, setLaunchArgs, "Extra CLI flags, e.g. --flag value")}
          </Row>
          {isClaude ? (
            <Row label="Auto-compact after" actions={config.includes("autoCompactWindow")
              ? <Button onClick={() => { setAutoCompactError(null); void patch("auto-compact-clear", { config: { autoCompactWindow: null } }); }} disabled={act.busy !== null}>Clear</Button>
              : <Button onClick={() => {
                  const trimmed = autoCompactWindow.trim();
                  const validationError = validateAutoCompactWindow(trimmed);
                  if (validationError) { setAutoCompactError(validationError); return; }
                  setAutoCompactError(null);
                  void patch("auto-compact", { config: { autoCompactWindow: trimmed } }).then((ok) => { if (ok) setAutoCompactWindow(""); });
                }} disabled={act.busy !== null || !autoCompactWindow.trim()}>Set</Button>}>
              {config.includes("autoCompactWindow") ? (
                "Configured"
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  {field("Auto-compact after", autoCompactWindow, (v) => {
                    setAutoCompactWindow(v);
                    setAutoCompactError(v.trim() ? validateAutoCompactWindow(v) : null);
                  }, "100000–1000000 (tokens)")}
                  <ErrorLine error={autoCompactError} />
                </div>
              )}
            </Row>
          ) : null}
          {isOpencode ? (
            <>
              <Row label="Server URL" actions={config.includes("serverUrl")
                ? <Button onClick={() => { setOpencodeServerUrlError(null); void patch("opencode-url-clear", { config: { serverUrl: null } }); }} disabled={act.busy !== null}>Clear</Button>
                : <Button onClick={() => {
                    const trimmed = opencodeServerUrl.trim();
                    const validationError = validateOpenCodeServerUrl(trimmed);
                    if (validationError) { setOpencodeServerUrlError(validationError); return; }
                    setOpencodeServerUrlError(null);
                    void patch("opencode-url", { config: { serverUrl: trimmed } }).then((ok) => { if (ok) setOpencodeServerUrl(""); });
                  }} disabled={act.busy !== null || !opencodeServerUrl.trim()}>Set</Button>}>
                {config.includes("serverUrl") ? (
                  "Configured"
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    {field("Server URL", opencodeServerUrl, (v) => {
                      setOpencodeServerUrl(v);
                      setOpencodeServerUrlError(v.trim() ? validateOpenCodeServerUrl(v) : null);
                    }, "http://127.0.0.1:4096")}
                    <ErrorLine error={opencodeServerUrlError} />
                  </div>
                )}
              </Row>
              <Row label="Server password" actions={config.includes("serverPassword")
                ? <Button onClick={() => void patch("opencode-password-clear", { config: { serverPassword: null } })} disabled={act.busy !== null}>Clear</Button>
                : <Button onClick={() => { const val = opencodeServerPassword.trim(); setOpencodeServerPassword(""); void patch("opencode-password", { config: { serverPassword: val } }); }} disabled={act.busy !== null || !opencodeServerPassword.trim()}>Set</Button>}>
                {config.includes("serverPassword") ? "Configured" : field("Server password", opencodeServerPassword, setOpencodeServerPassword, "Optional (kept private)", true)}
              </Row>
            </>
          ) : null}
          {homeKey ? (
            <Row label="Home folder" actions={customHome
              ? <Button onClick={() => void patch("home-clear", { config: { [homeKey]: null } })} disabled={act.busy !== null}>Use the default</Button>
              : <Button onClick={() => void patch("home", { config: { [homeKey]: home.trim() } }).then((ok) => { if (ok) setHome(""); })} disabled={act.busy !== null || !home.trim()}>Set</Button>}>
              {customHome ? "Custom home set" : field("Home folder", home, setHome, "Default; or an absolute path or ~/...")}
            </Row>
          ) : null}
          {isCodexExtra ? (
            <Row label="Shadow home" actions={config.includes("shadowHomePath")
              ? <Button onClick={() => void patch("shadow-home-clear", { config: { shadowHomePath: null } })} disabled={act.busy !== null}>Use the default</Button>
              : <Button onClick={() => void patch("shadow-home", { config: { shadowHomePath: shadowHome.trim() } }).then((ok) => { if (ok) setShadowHome(""); })} disabled={act.busy !== null || !shadowHome.trim()}>Set</Button>}>
              {config.includes("shadowHomePath") ? "Custom shadow home set" : field("Shadow home", shadowHome, setShadowHome, "Default isolated overlay; or an absolute path or ~/...")}
            </Row>
          ) : null}
          {isAntigravity ? (
            <>
              <Row label="Authentication mode">
                <select aria-label="Authentication mode" value={agyMethod} disabled={act.busy !== null} style={selectStyle}
                  onChange={(ev) => {
                    const prev = agyMethod;
                    const next = ev.target.value;
                    setAgyMethod(next);
                    void patch("agy-method", { config: { authMethod: next } }).then((ok) => { if (!ok) setAgyMethod(prev); });
                  }}>
                  {ANTIGRAVITY_AUTH_MODES.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                </select>
              </Row>
              {showAgyApiKey ? (
                <Row label="API key" actions={config.includes("apiKey")
                  ? <Button onClick={() => void patch("agy-key-clear", { config: { apiKey: null } })} disabled={act.busy !== null}>Clear</Button>
                  : <Button onClick={() => { const val = agyApiKey.trim(); setAgyApiKey(""); void patch("agy-key", { config: { apiKey: val } }); }} disabled={act.busy !== null || !agyApiKey.trim()}>Set</Button>}>
                  {config.includes("apiKey") ? "API key stored" : field("Gemini API key", agyApiKey, setAgyApiKey, "API key (kept private)", true)}
                </Row>
              ) : null}
              {showAgyGcp ? (
                <>
                  <Row label="GCP project" actions={config.includes("gcpProject")
                    ? <Button onClick={() => void patch("agy-project-clear", { config: { gcpProject: null } })} disabled={act.busy !== null}>Clear</Button>
                    : <Button onClick={() => void patch("agy-project", { config: { gcpProject: agyGcpProject.trim() } }).then((ok) => { if (ok) setAgyGcpProject(""); })} disabled={act.busy !== null || !agyGcpProject.trim()}>Set</Button>}>
                    {config.includes("gcpProject") ? "GCP project set" : field("GCP project", agyGcpProject, setAgyGcpProject, "my-gcp-project")}
                  </Row>
                  <Row label="GCP location" actions={config.includes("gcpLocation")
                    ? <Button onClick={() => void patch("agy-location-clear", { config: { gcpLocation: null } })} disabled={act.busy !== null}>Clear</Button>
                    : <Button onClick={() => void patch("agy-location", { config: { gcpLocation: agyGcpLocation.trim() } }).then((ok) => { if (ok) setAgyGcpLocation(""); })} disabled={act.busy !== null || !agyGcpLocation.trim()}>Set</Button>}>
                    {config.includes("gcpLocation") ? "GCP location set" : field("GCP location", agyGcpLocation, setAgyGcpLocation, "us-central1")}
                  </Row>
                </>
              ) : null}
            </>
          ) : null}
          {isAcp ? (
            <>
              <Row label="Command path" actions={config.includes("commandPath")
                ? <Button onClick={() => void patch("acp-cmd-clear", { config: { commandPath: null } })} disabled={act.busy !== null}>Use the default</Button>
                : <Button onClick={() => void patch("acp-cmd", { config: { commandPath: acpCommandPath.trim() } }).then((ok) => { if (ok) setAcpCommandPath(""); })} disabled={act.busy !== null || !acpCommandPath.trim()}>Set</Button>}>
                {config.includes("commandPath") ? "Custom command set" : field("ACP command path", acpCommandPath, setAcpCommandPath, "mcode or /path/to/agent")}
              </Row>
              <Row label="Command arguments" actions={config.includes("commandArgs")
                ? <Button onClick={() => void patch("acp-args-clear", { config: { commandArgs: null } })} disabled={act.busy !== null}>Use the default</Button>
                : <Button onClick={() => void patch("acp-args", { config: { commandArgs: acpCommandArgs.trim() } }).then((ok) => { if (ok) setAcpCommandArgs(""); })} disabled={act.busy !== null || !acpCommandArgs.trim()}>Set</Button>}>
                {config.includes("commandArgs") ? "Custom command arguments set" : field("ACP command arguments", acpCommandArgs, setAcpCommandArgs, "acp --stdio")}
              </Row>
              <Row label="Auth method" actions={config.includes("authMethodId")
                ? <Button onClick={() => void patch("acp-auth-clear", { config: { authMethodId: null } })} disabled={act.busy !== null}>Use the default</Button>
                : <Button onClick={() => void patch("acp-auth", { config: { authMethodId: acpAuthMethodId.trim() } }).then((ok) => { if (ok) setAcpAuthMethodId(""); })} disabled={act.busy !== null || !acpAuthMethodId.trim()}>Set</Button>}>
                {config.includes("authMethodId") ? "Preferred auth method set" : field("ACP auth method id", acpAuthMethodId, setAcpAuthMethodId, "Agent auth method id")}
              </Row>
              <Row label="Distribution" actions={config.includes("distribution")
                ? <Button onClick={() => {
                  const prev = acpDistribution;
                  setAcpDistribution("auto");
                  void patch("acp-dist-clear", { config: { distribution: null } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                }} disabled={act.busy !== null}>Use Auto</Button>
                : null}>
                <select aria-label="Distribution preference" value={acpDistribution} disabled={act.busy !== null} style={selectStyle}
                  onChange={(ev) => {
                    const prev = acpDistribution;
                    const next = ev.target.value;
                    setAcpDistribution(next);
                    void patch("acp-dist", { config: { distribution: next } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                  }}>
                  {ACP_DISTRIBUTIONS.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
                </select>
              </Row>
              {showMiniMaxQuota ? (
                <Row label="MiniMax Code quota">
                  <Toggle on={config.includes("readMiniMaxCodeQuota")} label="Read MiniMax Code quota" disabled={act.busy !== null}
                    onChange={(on) => void patch("minimax-quota", { config: { readMiniMaxCodeQuota: on ? "true" : "false" } })} />
                </Row>
              ) : null}
            </>
          ) : null}
          <Row label="Variables">
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {variables.length === 0 ? <span style={{ color: FAINT }}>None</span> : variables.map((v) => (
                <span key={v} style={{ alignItems: "center", display: "flex", gap: 8 }}>
                  <span style={{ fontFamily: "ui-monospace, Menlo, monospace", fontSize: 12 }}>{v}</span>
                  <Button label={`Remove ${v}`} onClick={() => void patch(`var-${v}`, { environment: [{ name: v, value: null }] })} disabled={act.busy !== null}>Remove</Button>
                </span>
              ))}
              <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
                {field("Variable name", varName, setVarName, "NAME")}
                {field("Variable value", varValue, setVarValue, "value (kept private)", true)}
                <Button disabled={act.busy !== null || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(varName.trim())}
                  onClick={() => { const nm = varName.trim(); const val = varValue; setVarValue(""); void patch("var-add", { environment: [{ name: nm, value: val, sensitive: true }] }).then((ok) => { if (ok) setVarName(""); }); }}>Add</Button>
              </span>
            </div>
          </Row>
          <Row
            label="Version"
            actions={e.probe.installed ? (
              <>
                {canReinstall ? (
                  <Button
                    actionId="reinstall"
                    disabled={act.busy !== null}
                    onClick={() => void act.run("reinstall", () => call("providerInstall.start", { instanceId: e.instanceId }))}
                  >
                    {act.busy === "reinstall" ? "Reinstalling\u2026" : "Reinstall"}
                  </Button>
                ) : null}
                <DisabledLifecycleButton method="server.updateProvider">Update CLI</DisabledLifecycleButton>
              </>
            ) : undefined}
          >
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.version ?? "Unknown"}</span>
              {e.probe.installed ? <span style={text(12, FAINT)}>{updateCapability.reason}</span> : null}
            </div>
          </Row>
          {isAcp && e.probe.installed ? (
            <Row
              label="Managed binary"
              actions={<DisabledLifecycleButton method="server.uninstallAcpRegistryManagedBinary">Uninstall binary</DisabledLifecycleButton>}
            >
              <span style={text(12, FAINT)}>{acpBinaryCapability.reason}</span>
            </Row>
          ) : showManagedCliRemove ? (
            <Row
              label="Managed CLI"
              actions={<DisabledLifecycleButton method="providerInstall.remove">Remove CLI</DisabledLifecycleButton>}
            >
              <span style={text(12, FAINT)}>{removeCliCapability.reason}</span>
            </Row>
          ) : null}
          <Row label="Instance id">{e.instanceId}</Row>
          {e.driver !== "acpRegistry" ? (
            <Row label="Account label" actions={<Button onClick={() => void save()} disabled={act.busy !== null || name.trim() === (e.displayName ?? "")}>Save</Button>}>
              {field("Account label", name, setName, "Work, Personal, ...")}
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
  if (/^https?:\/\//i.test(url)) window.open(url, "_blank", "noopener,noreferrer");
}

function clockTime(iso: string) {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

