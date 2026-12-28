// One provider, as plain sections (boards 1PBB-2 list+detail, 1Q0P-2 sign-in, 2LET-2 cloud opt-in, 2LEU-2 repair /
// install / another account). Every action is a provider command on the approved wire (docs/part2/provider-wire.md);
// what the wire cannot do yet is not offered.
import "../i18n/groups/providers.ts";
import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { confirmDialog, projectSettingsToast } from "../surfaces.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { useAction, useProviderCall, useProviderEntries, useProviderPort } from "./context.tsx";
import { CLOUD, DRIVERS } from "./catalogMeta.ts";
import { headerLine, providerState, readyNote, title, titleParts, iconOf, warningNote } from "./view.ts";
import { Button, DotMark, ErrorLine, FAINT, INK, Logo, MUTED, Row, Section, Toggle, text } from "./ui.tsx";
import type { ProviderAccountEdit } from "@goat2/contracts-rs";
import { accountsOf, isPaused } from "./accounts.ts";
import { editLanded, moveEdits, orderWithDefault, orderWithMove, withAccountEdits, withoutRefused, type AccountEdit, type ShownEdit } from "./accountChanges.ts";
import { holdDeleteFocus, settleDeleteFocus } from "./providerFocus.ts";
import { AccountCardList, type AccountCardActions } from "./AccountCardList.tsx";
import { heldStatus } from "./accountHealth.tsx";
import { AccountPolicyRows } from "./AccountPolicyRows.tsx";
import { AccountLogoutConfirm } from "./AccountLogoutConfirm.tsx";
import { AccountSection } from "./AccountSection.tsx";
import { AddAccountModal } from "./AddAccountModal.tsx";
import type { ProviderOrderState } from "./providerOrder.ts";
import { CodeModeSection } from "./CodeModeSection.tsx";
import { CodexHooksSection } from "./CodexHooksSection.tsx";
import { useSignInAfterInstall } from "./signInAfterInstall.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { INSTALLING, wireInstance } from "./providerInstance.ts";
import { UsageSection } from "./UsageSection.tsx";
import { ProviderDetailsSection } from "./ProviderDetailsSection.tsx";
import { InstallCard, InstallProgress, RepairCard } from "./ProviderSetupCards.tsx";

export { UsageSection } from "./UsageSection.tsx";
export { openUrl } from "./providerInstance.ts";
export { validateAutoCompactWindow, validateOpenCodeServerUrl } from "./ProviderDetailsSection.tsx";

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
  /** The person's provider order as the page's list holds it, so both show one state; without it accounts keep the
   * built-in order and cannot be reordered (the welcome screen). */
  providerOrder?: ProviderOrderState;
}

const FIXED_ORDER: ProviderOrderState = { order: [], save: null };

export function ProviderDetail({ entry: e, now, onKeptOff, onRemoved, onDeleted, onSelect, providerOrder = FIXED_ORDER }: DetailProps) {
  const tr = useWebT();
  const locale = useWebLocale();
  const scopeCtx = useSettingsMachineScope();
  const runsOnLabel =
    scopeCtx?.scope.kind === "environment" && !scopeCtx.scope.isLocal
      ? scopeCtx.scope.label
      : tr("providers.detail.thisMac");
  const call = useProviderCall();
  const listed = useProviderEntries();
  const entries = listed ?? [];
  const port = useProviderPort();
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
  // A settings write replaces the whole instance, so it starts from what the page shows, a rename on its way included.
  const setEnabled = (on: boolean) => {
    if (several) { turnAccount(e.instanceId, on); return; }
    void act.run("toggle", async () => {
      await call("goat2.setProviderInstance", wireInstance(e, { enabled: on }));
      onKeptOff(e.instanceId, !on);
    });
  };
  const remove = () => act.run("remove", async () => {
    const shown = account(e.instanceId) ?? e;
    if (shown.enabled) await call("goat2.setProviderInstance", wireInstance(shown, { enabled: false }));
    onRemoved(e.instanceId);
  });
  const asking = useRef(false);
  /** What the question before a deletion says. An account without a name of its own goes by its number, never as the whole provider. */
  const deleteQuestion = (x: ServerProviderEntry) => x.driver === "acpRegistry" ? tr("providers.detail.deleteConfirmAgent", { name: title(x) })
    : tr("providers.detail.deleteConfirmAccount", { name: titleParts(x).account ? title(x) : t.name + " · " + nameOf(x) });
  /** Asks, and gives back the account as it is after the answer, or null. Another window may remove the account meanwhile and
   * its id may go to a new one, which has to be asked about again. */
  const askToDelete = async (id: string): Promise<ServerProviderEntry | null> => {
    let x = latest.current.find(id);
    while (x) {
      const asked = latest.current.deleteQuestion(x);
      const email = x.probe.auth.email;
      if (!(await confirmDialog(asked, { variant: "destructive", initialFocus: "cancel" })) || page.current === null) return null;
      x = latest.current.find(id);
      const emailNow = x?.probe.auth.email;
      if (x && latest.current.deleteQuestion(x) === asked && (!email || !emailNow || email === emailNow)) return x;
    }
    // Gone already: the focus moves on as after a deletion.
    holdDeleteFocus(port, id, latest.current.near(id), null);
    settleDeleteFocus(page.current, port, latest.current.entries);
    return null;
  };
  /** Deletes the provider on the page or an account from its card. The question comes before the page turns busy: a busy
   * page disables the pressed button, and Cancel could not give the focus back to it. */
  const deleteInstance = async (id: string) => {
    if (asking.current) return;
    asking.current = true;
    const pressed = document.activeElement;
    const x = await askToDelete(id).finally(() => { asking.current = false; });
    if (!x) return;
    await act.run("delete", async () => {
      await deleteOnHost(x.instanceId, pressed);
      // GOAT 1 (ProviderSettingsPanel.tsx deleteInstance): a registry agent's downloaded binary goes with its entry; the
      // host keeps it while another agent still uses it. The entry is gone either way, so a failure only warns.
      if (x.driver === "acpRegistry" && x.acpAgentId && !x.config?.includes("commandPath")) {
        await call("server.uninstallAcpRegistryManagedBinary", { agentId: x.acpAgentId }).catch((error: unknown) => {
          projectSettingsToast("warning", tr("providers.detail.binaryLeft"), error instanceof Error ? error.message : undefined);
        });
      }
      if (onDeleted) onDeleted(x.instanceId);
      else onKeptOff(x.instanceId, false);
    });
  };
  /** The host may send its list before or after its answer, so the page is told first where the focus goes. */
  const deleteOnHost = async (id: string, pressed: Element | null) => {
    const focus = holdDeleteFocus(port, id, latest.current.near(id), pressed);
    try {
      await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId: id });
    } catch (error) {
      focus.refused();
      throw error;
    }
  };
  const refresh = () => act.run("refresh", async () => { await call("server.refreshProviders", { instanceId: e.instanceId }); });
  const page = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [adding, setAdding] = useState(false);
  const [signingOut, setSigningOut] = useState<string | null>(null);
  // An open sign-out dialog keeps the focus until it closes.
  useEffect(() => { if (signingOut === null) settleDeleteFocus(page.current, port, entries); }, [entries, port, act.busy, signingOut]);
  // Rename and Pause show at once: an edit stays on screen until the host's list answers it, or goes when it is refused.
  const [edits, setEdits] = useState<ReadonlyMap<string, ShownEdit>>(() => new Map());
  const latestEntries = useLatestRef(entries);
  const open = [...edits].filter(([id, shown]) => !editLanded(entries.find((x) => x.instanceId === id), shown));
  if (open.length < edits.size) setEdits(new Map(open));
  const edited = withAccountEdits(entries, edits);
  const accounts = e.driver === "acpRegistry" ? [] : accountsOf(edited, e, providerOrder, { withBuiltIn: true });
  const several = accounts.length > 1;
  const account = (instanceId: string) => edited.find((x) => x.instanceId === instanceId);
  const nameOf = (x: ServerProviderEntry) => titleParts(x).account ?? tr("providers.detail.accountN", { count: accounts.indexOf(x) + 1 });
  /** The cards that may take the focus when this one goes: the next ones, then the ones before. None when the page goes too. */
  const near = (id: string) => {
    const at = accounts.findIndex((x) => x.instanceId === id);
    const others = at < 0 ? accounts : [...accounts.slice(at + 1), ...accounts.slice(0, at).reverse()];
    return id === e.instanceId ? [] : others.map((x) => x.instanceId);
  };
  // What a deletion reads after its question: the page as it is then. Before the first list only the page's own entry is known.
  const latest = useLatestRef({ entries, near, deleteQuestion, find: (id: string) => account(id) ?? (listed === null && id === e.instanceId ? e : undefined) });
  const leaving = signingOut === null ? undefined : account(signingOut);
  const saveOrder = providerOrder.save;
  const savePolicy = providerOrder.accounts?.savePolicy ?? null;
  // The order shows at once too (useProviderOrder), so a second click never waits for the first one's answer.
  const reorder = (next: string[] | null) => {
    if (next === null || saveOrder === null) return;
    act.setError(null);
    void saveOrder(next).then((refused) => { if (refused !== null) act.setError(tr("providers.order.saveFailed", { error: refused })); });
  };
  const kept = providerOrder.accounts ?? null;
  const editHost = kept?.edit ?? null;
  // The host's pause outlives the other accounts, and only the card can end it.
  const shownEntry = account(e.instanceId) ?? e;
  const cards = several || (kept !== null && accounts.length > 0 && isPaused({ ...shownEntry, enabled: true }, providerOrder));
  const held = heldStatus(tr, shownEntry, providerOrder, now);
  /** Sends edits to a host that keeps the account settings; the hook shows them at once and takes a refused one back. */
  const patchAccounts = (edits: readonly ProviderAccountEdit[] | null) => {
    if (edits === null || editHost === null) return;
    act.setError(null);
    void editHost(e.driver, edits).then((refused) => { if (refused !== null) act.setError(refused); });
  };
  /** Sends one account's change; true when the host took it. */
  const editAccount = async (id: string, edit: AccountEdit): Promise<boolean> => {
    const x = account(id);
    if (!x) return false;
    act.setError(null);
    setEdits((m) => new Map(m).set(id, { edit: { ...m.get(id)?.edit, ...edit }, waiting: (m.get(id)?.waiting ?? 0) + 1, answered: null }));
    // Only the name goes out where the host takes it alone, so a change made elsewhere at the same time stays.
    const name = editHost !== null && edit.enabled === undefined ? edit.displayName : undefined;
    const sent = editHost !== null && name !== undefined
      ? editHost(x.driver, [{ kind: "set_display_name", instanceId: id, displayName: name }]).then((refused) => { if (refused !== null) throw new Error(refused); })
      : call("goat2.setProviderInstance", wireInstance(x, edit));
    return await sent.then(() => {
      const answered = latestEntries.current.find((y) => y.instanceId === id) ?? null;
      setEdits((m) => { const shown = m.get(id); return shown ? new Map(m).set(id, { ...shown, waiting: shown.waiting - 1, answered }) : m; });
      return true;
    }, (error: unknown) => {
      const now = latestEntries.current.find((y) => y.instanceId === id) ?? null;
      setEdits((m) => { const shown = m.get(id); return shown ? new Map(m).set(id, withoutRefused(shown, edit, now)) : m; });
      act.setError(error instanceof Error ? error.message : String(error));
      return false;
    });
  };
  const turnAccount = (id: string, on: boolean) => { void editAccount(id, { enabled: on }).then((took) => { if (took) onKeptOff(id, !on); }); };
  const accountActions: AccountCardActions = {
    onOpen: onSelect,
    onSetDefault: kept ? (instanceId) => patchAccounts([{ kind: "set_default", instanceId }])
      : saveOrder === null ? null : (id) => reorder(orderWithDefault(edited, id, providerOrder.order)),
    onMove: kept ? (id, step) => patchAccounts(moveEdits(edited, id, step, providerOrder))
      : saveOrder === null ? null : (id, step) => reorder(orderWithMove(edited, id, step, providerOrder.order)),
    canMove: (id, step) => (kept ? moveEdits(edited, id, step, providerOrder) : orderWithMove(edited, id, step, providerOrder.order)) !== null,
    onRename: (id, displayName) => { void editAccount(id, { displayName }); },
    onPause: (id, paused) => {
      const x = account(id);
      if (!x) return;
      flushSync(() => {
        // An account turned off by the header switch, or by an earlier version's Pause, comes back with the same click.
        if (!kept || (!paused && !x.enabled)) turnAccount(id, !paused);
        if (kept && isPaused({ ...x, enabled: true }, providerOrder) !== paused) patchAccounts([{ kind: "set_paused", instanceId: id, paused }]);
      });
      // A single account's card goes with its pause, and the button with it.
      if (!several && !paused) heading.current?.focus();
    },
    onSignOut: (id) => { act.setError(null); setSigningOut(id); },
    onDelete: (id) => void deleteInstance(id),
  };
  const leaveAccount = async (id: string, how: "logout" | "delete") => {
    const done = await act.run(how, async () => {
      if (how === "logout") { await call("providerAuth.logout", { instanceId: id }); return; }
      await deleteOnHost(id, null);
      if (onDeleted) onDeleted(id);
      else onKeptOff(id, false);
    });
    if (done) setSigningOut(null);
  };
  const { signInAfterInstall, markStarted } = useSignInAfterInstall(e);
  const driverCloud = DRIVERS[e.driver]?.cloud;
  const install = () => act.run("install", async () => { markStarted(); await call("providerInstall.start", { instanceId: e.instanceId }); });
  const cancelInstall = () => act.run("install-cancel", () => call("providerInstall.cancel", { instanceId: e.instanceId, operationId: e.install?.operationId ?? "" }));

  return (
    <div ref={page} data-provider-detail={e.instanceId} data-settings-ld-pad="" style={{ display: "flex", flexDirection: "column", maxWidth: 720, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 12, paddingBottom: 6 }}>
        <Logo icon={iconOf(e)} tile={36} />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h1 ref={heading} tabIndex={-1} style={{ margin: 0, ...text(18, INK, 600) }}>{t.name}{t.account ? <span style={{ color: FAINT }}> · {t.account}</span> : null}</h1>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            <DotMark dot={(held ?? state).dot} />
            <span data-provider-state="" style={text(12, MUTED)}>{headerLine(e, now, locale, held?.word)}</span>
          </div>
        </div>
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
          <span style={text(12, MUTED)}>{(account(e.instanceId) ?? e).enabled ? tr("providers.detail.on") : tr("providers.state.off")}</span>
          <Toggle on={(account(e.instanceId) ?? e).enabled} label={tr("providers.detail.toggleAria", { name: t.name })} disabled={act.busy === "toggle" || removing} onChange={setEnabled} />
          <Button actionId="check" disabled={act.busy !== null} onClick={() => void refresh()}>
            <RefreshIcon />
            {checking ? tr("providers.action.checking") : tr("providers.action.check")}
          </Button>
          {isDeletable ? (
            <Button danger actionId="delete" disabled={act.busy !== null} onClick={() => void deleteInstance(e.instanceId)}>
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
      {cards ? <AccountCardList accounts={accounts} view={providerOrder} current={e.instanceId} now={now} busy={act.busy !== null || (kept !== null && editHost === null)} actions={accountActions} /> : null}
      {kept && e.driver !== "acpRegistry" && e.probe.installed ? <AccountPolicyRows driver={e.driver} several={several} policy={kept.policy}
        onChange={savePolicy ? (patch) => { act.setError(null); void savePolicy(patch).then((refused) => { if (refused !== null) act.setError(refused); }); } : null} /> : null}
      <AccountSection e={e} onAddAccount={e.driver === "acpRegistry" ? null : () => setAdding(true)} autoSignIn={signInAfterInstall}
        onSignOut={several ? () => accountActions.onSignOut(e.instanceId) : undefined} />
      {/* The cards already show each account's limits. */}
      {cards && e.usage?.status !== "unavailable" ? null : <UsageSection e={e} now={now} />}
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
      <ProviderDetailsSection e={e} open={details} onToggle={() => setDetails((d) => !d)} />
      {adding ? <AddAccountModal provider={e} machine={runsOnLabel} onClose={() => setAdding(false)} onAdded={(id) => { onKeptOff(id, false); onSelect(id); }} /> : null}
      {leaving ? (
        <AccountLogoutConfirm account={nameOf(leaving)} provider={t.name} busy={act.busy !== null} error={act.error} onClose={() => { act.setError(null); setSigningOut(null); }}
          onSignOut={() => void leaveAccount(leaving.instanceId, "logout")}
          onDelete={leaving.instanceId === leaving.driver ? null : () => void leaveAccount(leaving.instanceId, "delete")} />
      ) : null}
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
    <div style={{ alignItems: "center", backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)", borderRadius: "var(--radius-control)", display: "flex", gap: 10, marginTop: 10, paddingBlock: 12, paddingInline: 14 }}>
      <DotMark dot={s.busy === null ? "needs" : "blue"} />
      <span style={text(13)}>{why}</span>
    </div>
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
      <div style={{ alignItems: "start", display: "flex", gap: 12 }}>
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
