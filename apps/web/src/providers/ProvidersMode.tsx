import "../i18n/groups/providers.ts";
import { localizeHostError } from "../i18n/hostErrors";
// Settings > Providers (boards 1PBB-2, 1Q0P-2, 1QAN-2, 2LET-2, 2LEU-2, 2LEV-2; owner rule: Settings configures, the
// rail operates): the settings nav in the sidebar, and in the main pane a flat column of the providers you added next
// to the selected one, the catalog or the first run. Data: the host's provider list through the provider port
// (providers/context.tsx); look: the boards (providers/ui.tsx).
import { useRef, useState, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { useHostContext } from "../host/HostProvider.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import { SettingsScopeSentence, useSettingsMachineScope } from "../settings/settingsScope.tsx";
import type { ServerProviderEntry } from "./wire.ts";
import { RemoteProvidersScope } from "./RemoteProvidersScope.tsx";
import { useAction, useProviderCall, useProviderEntries, useProvidersRefused } from "./context.tsx";
import { isAddableCatalogItem, performCatalogItem, useAcpRegistrySearch, useCatalogAction } from "./catalogActions.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import { Catalog } from "./Catalog.tsx";
import { FirstRun } from "./FirstRun.tsx";
import { addedProviders, ago, catalog, iconOf, title } from "./view.ts";
import { DotMark, ErrorLine, FAINT, INK, LINE, Logo, MUTED, Plus, text } from "./ui.tsx";
import { useWebT } from "../i18n/index.ts";
import { SettingsBackToList, SettingsListDetail } from "../settings/SettingsListDetail.tsx";
import { accountGroupKey, type AccountView } from "./accounts.ts";
import { groupMatches, groupStatus, moveGroup, openAccount, primaryAccount, providerGroups, type OpenAccount, type ProviderGroup } from "./providerGroups.ts";
import { useProviderOrder } from "./providerOrder.ts";
import { ProviderOrderList } from "./ProviderOrderList.tsx";
import { focusOpenedProvider } from "./providerFocus.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { HintTooltip } from "../HintTooltip.tsx";

type SetUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void;

export function ProvidersMode({ ui, setUi, top, rail, nav, sidebar }: { ui: UiState; setUi: SetUi; top: ReactNode; rail: ReactNode; nav: ReactNode; sidebar?: ReactNode }) {
  return <P.Frame floor="page" top={top} rail={rail} sidebar={sidebar !== undefined ? sidebar : ui.sidebarOpen ? nav : null} main={<ProvidersContent ui={ui} setUi={setUi} />} />;
}

export function ProvidersContent({ ui, setUi }: { ui: UiState; setUi: SetUi }) {
  const tr = useWebT();
  const scopeCtx = useSettingsMachineScope();
  const scopeVisible = scopeCtx?.visible === true;
  // Target resolution is driven strictly by `scopeCtx.scope`, never by UI picker `visible`.
  const activeScope = scopeCtx?.scope ?? null;

  const scopeHeader = scopeVisible ? (
    <div
      data-providers-scope-bar=""
      style={{
        borderBottom: `1px solid ${LINE}`,
        flexShrink: 0,
        paddingBlock: 10,
        paddingInline: 16,
      }}
    >
      <SettingsScopeSentence compact />
    </div>
  ) : null;

  let body: ReactNode;
  if (activeScope?.kind === "loading") {
    body = <Centered>{tr("providers.loading")}</Centered>;
  } else if (activeScope?.kind === "unavailable") {
    body = <Centered>{activeScope.message}</Centered>;
  } else if (activeScope?.kind === "environment" && !activeScope.isLocal && !activeScope.online) {
    body = <Centered>{tr("providers.reconnectMachine", { machine: activeScope.label })}</Centered>;
  } else if (activeScope?.kind === "environment" && !activeScope.isLocal && activeScope.remoteMachine) {
    body = (
      <RemoteProvidersScope key={activeScope.remoteMachine.nodeId} machine={activeScope.remoteMachine}>
        <ProvidersWorkspace ui={ui} setUi={setUi} />
      </RemoteProvidersScope>
    );
  } else {
    body = <ProvidersWorkspace key="local" ui={ui} setUi={setUi} />;
  }

  return (
    <div data-settings-page="providers" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, minHeight: 0 }}>
      {scopeHeader}
      <div style={{ display: "flex", flex: "1 1 0%", minWidth: 0, minHeight: 0 }}>{body}</div>
    </div>
  );
}

function ProvidersWorkspace({ ui, setUi }: { ui: UiState; setUi: SetUi }) {
  const tr = useWebT();
  const entries = useProviderEntries();
  const now = useHostContext().now().getTime();
  const keptOff = ui.providersKeptOff ?? [];
  const hidden = ui.providersHidden ?? [];
  // goat-si/goat#4257: the person's order (host setting providerOrder for the machine in scope).
  const providerOrder = useProviderOrder({ scoped: true });
  const added = entries ? addedProviders(entries, keptOff, hidden, providerOrder.order) : [];
  const groups = entries ? providerGroups(entries, added, providerOrder) : [];
  const [orderStatus, setOrderStatus] = useState("");
  const [orderError, setOrderError] = useState<string | null>(null);
  // Only the newest move reports a refusal; an older move's late refusal says nothing about the order shown now.
  const lastMove = useRef(0);
  const saveOrder = providerOrder.save;
  // The saved order lists the accounts of the providers shown now, so one the host no longer reports drops out of it.
  const moveTo = saveOrder
    ? (key: string, toIndex: number) => {
        const next = moveGroup(groups, entries ?? [], providerOrder.order, key, toIndex);
        if (next === null) return;
        const move = ++lastMove.current;
        setOrderError(null);
        setOrderStatus(tr("providers.order.moved", { name: groups.find((g) => g.key === key)?.name ?? key, position: next.position, count: groups.length }));
        void saveOrder(next.order).then((error) => {
          if (error !== null && move === lastMove.current) setOrderError(error);
        });
      }
    : null;
  const view = ui.settingsSearch?.view === "add" ? "add" : "detail";
  const wanted = ui.settingsSearch?.instanceId;
  const scopeMachine = ui.settingsSearch?.scopeMachine ?? null;
  // The account on the page, kept while the address stays the same (providerGroups.ts openAccount).
  const [shown, setShown] = useState<OpenAccount | null>(null);
  const settled = providerOrder.settled === true;
  const opened = openAccount({ entries: entries ?? [], groups, hidden, view: providerOrder, wanted, before: shown, settled, fallback: added[0] });
  const open = opened?.open;
  if (open && (settled || !open.landed) && (shown?.wanted !== open.wanted || shown?.id !== open.id || shown.key !== open.key || shown.landed !== open.landed)) setShown(open);
  const selected = opened?.entry ?? null;
  const withScopeSearch = (s: UiState, next: Record<string, string>): Record<string, string> =>
    s.settingsSearch?.scopeMachine ? { scopeMachine: s.settingsSearch.scopeMachine, ...next } : next;
  const select = (instanceId: string) => setUi((s) => ({ settingsSearch: withScopeSearch(s, { instanceId }) }));
  const openCatalog = () => setUi((s) => ({ settingsSearch: withScopeSearch(s, { view: "add" }) }));
  // Drill-down (narrow pages): a picked provider or the catalog opens the detail; the first run has no list to go back to.
  // Back keeps the selection (the list marks and focuses the row that was open); `list` only says the list is showing.
  const showList = () => setUi((s) => {
    const open = s.settingsSearch?.instanceId;
    return { settingsSearch: withScopeSearch(s, { ...(open ? { instanceId: open } : {}), list: "1" }) };
  });
  const listShown = ui.settingsSearch?.list === "1";
  const detailOpen = added.length === 0 || (!listShown && (view === "add" || (wanted !== undefined && open?.landed === false)));
  // Switched off here: stays listed. Switched on or added again: no longer hidden.
  const setKeptOff = (instanceId: string, kept: boolean) => setUi((s) => {
    const list = (s.providersKeptOff ?? []).filter((id) => id !== instanceId);
    return { providersKeptOff: kept ? [...list, instanceId] : list, providersHidden: (s.providersHidden ?? []).filter((id) => id !== instanceId) };
  });
  // The page moves on to another account of the same provider, if it has one by the time the host answers. Only the
  // name changes, so a list the person went back to meanwhile stays.
  const latest = useLatestRef({ groups, view: providerOrder });
  const hide = (instanceId: string) => {
    const now = latest.current;
    const group = now.groups.find((g) => g.members.some((e) => e.instanceId === instanceId));
    const next = group && primaryAccount({ ...group, accounts: group.accounts.filter((e) => e.instanceId !== instanceId) }, now.view);
    setUi((s) => ({
      providersKeptOff: (s.providersKeptOff ?? []).filter((id) => id !== instanceId),
      providersHidden: [...(s.providersHidden ?? []).filter((id) => id !== instanceId), instanceId],
      ...(next && s.settingsSearch?.instanceId === instanceId ? { settingsSearch: { ...s.settingsSearch, instanceId: next.instanceId } } : {}),
    }));
  };
  // Deleted on the host: clear any local UI-state markers without hiding the id if re-added later.
  const forget = (instanceId: string) => setUi((s) => ({
    providersKeptOff: (s.providersKeptOff ?? []).filter((id) => id !== instanceId),
    providersHidden: (s.providersHidden ?? []).filter((id) => id !== instanceId),
  }));
  const onAdded = (id: string) => { setKeptOff(id, false); select(id); };
  const onAddCustom = (name: string) => setUi((s) => {
    const prev = Number(s.settingsSearch?.customNonce ?? 0);
    const next = Number.isFinite(prev) ? prev + 1 : 1;
    return { settingsSearch: withScopeSearch(s, { view: "add", customName: name, customNonce: String(next) }) };
  });

  const refused = useProvidersRefused();
  let main: ReactNode;
  if (!entries && refused) main = <Centered>{tr("providers.unavailableOnHost", { reason: refused })}</Centered>;
  else if (!entries) main = <Centered>{tr("providers.loading")}</Centered>;
  else if (view === "add") main = <Catalog key={ui.settingsSearch?.customNonce ?? ui.settingsSearch?.customName ?? ""} entries={entries} keptOff={keptOff} hidden={hidden} onAdded={onAdded} initialCustomName={ui.settingsSearch?.customName} />;
  else if (!selected) main = <FirstRun entries={entries} keptOff={keptOff} hidden={hidden} onAdded={onAdded} onBrowse={openCatalog} />;
  else main = <ProviderDetail key={selected.instanceId} entry={selected} now={now} onKeptOff={setKeptOff} onRemoved={hide} onDeleted={forget} onSelect={select} providerOrder={providerOrder} />;

  const list = (
    <ProvidersSidebar
      groups={groups}
      allEntries={entries}
      keptOff={keptOff}
      hidden={hidden}
      checkedAt={entries ? latestCheck(entries.map((e) => e.probe.checkedAt)) : null}
      now={now}
      selected={view === "add" ? null : selected}
      catalogOpen={view === "add"}
      onSelect={select}
      onAdd={openCatalog}
      onAdded={onAdded}
      onAddCustom={onAddCustom}
      onMove={moveTo}
      orderStatus={orderStatus}
      orderError={orderError}
      view={providerOrder}
    />
  );
  return (
    <SettingsListDetail open={detailOpen}>
      {list}
      <div data-providers-main="" data-settings-ld-detail="" ref={(main) => focusOpenedProvider(main, view === "add" ? null : selected?.instanceId ?? null, scopeMachine)} style={{ alignItems: "center", display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, minHeight: 0, overflow: "auto" }}>
        {added.length > 0 ? <SettingsBackToList list={tr("providers.sidebar.title")} onBack={showList} padInline={32} maxWidth={view === "add" ? 760 : 720} /> : null}
        {main}
      </div>
    </SettingsListDetail>
  );
}

function Centered({ children }: { children: ReactNode }) {
  return <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center", ...text(13, MUTED) }}>{children}</div>;
}

const latestCheck = (all: string[]) => all.reduce<string | null>((a, b) => (a === null || Date.parse(b) > Date.parse(a) ? b : a), null);

function ProvidersSidebar({
  groups,
  allEntries,
  keptOff,
  hidden,
  checkedAt,
  now,
  selected,
  catalogOpen,
  onSelect,
  onAdd,
  onAdded,
  onAddCustom,
  onMove,
  orderStatus,
  orderError,
  view,
}: {
  groups: ReadonlyArray<ProviderGroup>;
  allEntries: ReadonlyArray<ServerProviderEntry> | null;
  keptOff: ReadonlyArray<string>;
  hidden: ReadonlyArray<string>;
  checkedAt: string | null;
  now: number;
  /** The account on the page; its provider's row is the current one. */
  selected: ServerProviderEntry | null;
  catalogOpen: boolean;
  onSelect: (instanceId: string) => void;
  onAdd: () => void;
  onAdded: (instanceId: string) => void;
  onAddCustom: (name: string) => void;
  onMove: ((key: string, toIndex: number) => void) | null;
  orderStatus: string;
  orderError: string | null;
  view: AccountView;
}) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const [query, setQuery] = useState("");
  const trimmedQuery = query.trim();
  const entriesLoaded = allEntries !== null;
  const { registry } = useAcpRegistrySearch(trimmedQuery, entriesLoaded && trimmedQuery.length > 0);
  const { running: catalogBusy, error: catalogError } = useCatalogAction();
  const shown = groups.filter((g) => groupMatches(g, query));
  const addable = entriesLoaded && trimmedQuery.length > 0
    ? catalog(allEntries, keptOff, registry, "all", trimmedQuery, hidden)
      .filter((item) => !item.added && isAddableCatalogItem(item))
    : [];
  const normalizedQuery = trimmedQuery.toLowerCase();
  const hasExactMatch = trimmedQuery.length > 0 && (
    shown.some((g) => [g.name, ...g.accounts.map(title)].some((name) => name.toLowerCase() === normalizedQuery))
    || addable.some((item) => item.name.toLowerCase() === normalizedQuery)
  );
  return (
    <nav aria-label={tr("providers.sidebar.title")} data-providers-sidebar="" data-settings-ld-list="" style={{ borderRight: "1px solid var(--goat2-border, #ECECEC)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, gap: 2, paddingBottom: 8, paddingInline: 8, paddingTop: 10, width: 280, minHeight: 0 }}>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", justifyContent: "space-between", paddingBottom: 8, paddingInline: 8, paddingTop: 4 }}>
        <div style={{ ...text(13, INK, 600), flexShrink: 0 }}>{tr("providers.sidebar.title")}</div>
        {/* The check status is text beside the button, so the button's name ("Check all providers again") is all a
            person sees on it (WCAG 2.5.3 Label in Name); the icon button keeps a 24px target (2.5.8). */}
        <div style={{ alignItems: "center", display: "flex", gap: 2, marginInlineStart: "auto" }}>
          <span data-providers-check-status="" style={text(11, act.error ? "var(--goat2-danger, #D83A3A)" : FAINT)}>{act.busy ? tr("providers.action.checking") : act.error ? tr("providers.sidebar.checkFailed") : checkedAt ? tr("providers.sidebar.checkedAgo", { ago: ago(checkedAt, now) }) : ""}</span>
          <HintTooltip label={act.error ? localizeHostError(act.error) : tr("providers.sidebar.checkAll")} describe={Boolean(act.error)}>
            <button type="button" aria-label={tr("providers.sidebar.checkAll")} disabled={act.busy !== null}
              onClick={() => void act.run("refresh", () => call("server.refreshProviders", {}))}
              style={{ all: "unset", alignItems: "center", borderRadius: "var(--radius-mark)", cursor: "pointer", display: "flex", height: 24, justifyContent: "center", width: 24 }}>
              <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7" fill="none" stroke={FAINT} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </button>
          </HintTooltip>
        </div>
      </div>
      <label style={{ alignItems: "center", backgroundColor: "var(--surface-row-hover)", borderRadius: "calc(var(--radius-control) - 2px)", display: "flex", flexShrink: 0, gap: 8, height: 32, marginBottom: 8, paddingInline: 10 }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
        <input aria-label={tr("providers.sidebar.search")} placeholder={tr("providers.sidebar.search")} value={query} onChange={(e) => setQuery(e.target.value)} style={{ all: "unset", flex: 1, minWidth: 0, ...text(13) }} />
        {query.length > 0 ? (
          <button
            type="button"
            aria-label={tr("providers.sidebar.clearSearch")}
            onClick={() => setQuery("")}
            style={{ all: "unset", alignItems: "center", borderRadius: 99, cursor: "pointer", display: "flex", flexShrink: 0, height: 18, justifyContent: "center", width: 18 }}
          >
            <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" fill="none" stroke={FAINT} strokeWidth="2" strokeLinecap="round" />
            </svg>
          </button>
        ) : null}
      </label>
      <div data-providers-list="" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, overflow: "auto", minHeight: 0 }}>
        <ProviderOrderList status={orderStatus} onMove={trimmedQuery ? null : onMove} rows={shown.flatMap((g) => {
          const primary = primaryAccount(g, view);
          if (!primary) return [];
          const status = groupStatus(tr, g, view, now);
          const on = selected !== null && accountGroupKey(selected) === g.key;
          const reorderable = onMove !== null && !trimmedQuery && shown.length > 1;
          return [{ id: g.key, name: g.name, row: (
            <button type="button" data-provider-row={g.key} aria-current={on ? "page" : undefined} onClick={() => onSelect((on ? selected : primary).instanceId)}
              style={{ all: "unset", boxSizing: "border-box", alignItems: "center", borderRadius: "calc(var(--radius-control) - 2px)", display: "flex", flexShrink: 0, gap: 10, paddingBlock: 8, paddingInline: 10, cursor: "pointer", width: "100%", ...(reorderable ? { paddingInlineEnd: 28 } : {}), ...(on ? { backgroundColor: "var(--goat2-row-selected, #E9E9E9)" } : {}) }}>
              <Logo icon={iconOf(primary)} />
              <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
                <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{g.name}</span>
                <span style={{ alignItems: "center", display: "flex", gap: 6 }}>
                  <DotMark dot={status.dot} />
                  {/* A long state gives way first; the number of accounts always shows. */}
                  <span style={{ display: "flex", minWidth: 0 }}>
                    <span style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{status.word}</span>
                    {status.count === null ? null : <span data-provider-account-count="" style={{ ...text(12, MUTED), flexShrink: 0, whiteSpace: "pre" }}>{" \u00b7 " + tr("providers.sidebar.accountCount", { count: status.count })}</span>}
                  </span>
                </span>
              </span>
            </button>
          ) }];
        })} />
        {orderError ? (
          <div data-providers-order-error="" style={{ flexShrink: 0, paddingInline: 10, paddingTop: 4 }}>
            <ErrorLine error={tr("providers.order.saveFailed", { error: orderError })} />
          </div>
        ) : null}
        {!trimmedQuery ? (
          <div style={shown.length > 0 ? { borderTop: `1px solid ${LINE}`, marginTop: 6, paddingTop: 6, flexShrink: 0 } : { flexShrink: 0 }}>
            <button type="button" data-add-provider-row="" onClick={onAdd} aria-current={catalogOpen ? "page" : undefined}
              style={{ all: "unset", boxSizing: "border-box", alignItems: "center", borderRadius: "calc(var(--radius-control) - 2px)", display: "flex", gap: 8, paddingBlock: 9, paddingInline: 10, width: "100%", cursor: "pointer", ...(catalogOpen ? { backgroundColor: "var(--goat2-row-selected, #E9E9E9)" } : {}) }}>
              <Plus /><span style={text(13, INK, 500)}>{tr("providers.addProvider")}</span>
            </button>
          </div>
        ) : (
          <>
            {addable.length > 0 ? (
              <div
                data-providers-search-addable=""
                style={{
                  display: "flex",
                  flexDirection: "column",
                  flexShrink: 0,
                  gap: 2,
                  ...(shown.length > 0 ? { borderTop: `1px solid ${LINE}`, marginTop: 6, paddingTop: 8 } : { paddingTop: 4 }),
                }}
              >
                <div style={{ ...text(11, FAINT, 600), letterSpacing: "0.02em", paddingBottom: 4, paddingInline: 10, textTransform: "uppercase" }}>
                  {tr("providers.sidebar.availableToAdd")}
                </div>
                {addable.map((item) => {
                  const itemBusy = catalogBusy === item.key;
                  const pillLabel = itemBusy ? (item.action.kind === "install" ? tr("providers.action.installing") : tr("providers.action.adding")) : tr("providers.sidebar.addPill");
                  return (
                    <button
                      key={item.key}
                      type="button"
                      data-search-add-item={item.key}
                      disabled={catalogBusy !== null}
                      onClick={() => { if (!allEntries) return; void performCatalogItem(call, allEntries, item, (id) => { setQuery(""); onAdded(id); }); }}
                      style={{
                        all: "unset",
                        boxSizing: "border-box",
                        alignItems: "center",
                        borderRadius: "calc(var(--radius-control) - 2px)",
                        display: "flex",
                        flexShrink: 0,
                        gap: 10,
                        paddingBlock: 7,
                        paddingInline: 10,
                        width: "100%",
                        cursor: catalogBusy !== null ? "default" : "pointer",
                        opacity: catalogBusy !== null && !itemBusy ? 0.55 : 1,
                      }}
                    >
                      <Logo icon={item.icon} />
                      <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
                        <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{item.name}</span>
                        <span style={{ ...text(11, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{item.badge}</span>
                      </span>
                      <span
                        style={{
                          ...text(11, INK, 500),
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          borderRadius: 99,
                          boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
                          flexShrink: 0,
                          paddingBlock: 2,
                          paddingInline: 8,
                          whiteSpace: "nowrap",
                        }}
                      >
                        {pillLabel}
                      </span>
                    </button>
                  );
                })}
              </div>
            ) : null}
            {catalogError ? (
              <div style={{ flexShrink: 0, paddingInline: 10, paddingTop: 4 }}>
                <ErrorLine error={catalogError} />
              </div>
            ) : null}
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                flexShrink: 0,
                gap: 2,
                ...(shown.length > 0 || addable.length > 0 ? { borderTop: `1px solid ${LINE}`, marginTop: 6, paddingTop: 6 } : {}),
              }}
            >
              {shown.length === 0 && addable.length === 0 ? (
                <div style={{ ...text(12, FAINT), padding: "6px 10px 4px" }}>{tr("providers.sidebar.noMatch")}</div>
              ) : null}
              <button
                type="button"
                data-search-add-custom=""
                disabled={catalogBusy !== null || !entriesLoaded}
                onClick={() => { setQuery(""); onAddCustom(trimmedQuery); }}
                style={{
                  all: "unset",
                  boxSizing: "border-box",
                  alignItems: "center",
                  borderRadius: "calc(var(--radius-control) - 2px)",
                  display: "flex",
                  flexShrink: 0,
                  gap: 8,
                  paddingBlock: 8,
                  paddingInline: 10,
                  width: "100%",
                  cursor: catalogBusy !== null || !entriesLoaded ? "default" : "pointer",
                  opacity: catalogBusy !== null || !entriesLoaded ? 0.55 : 1,
                }}
              >
                <Plus />
                {hasExactMatch ? (
                  <span style={text(13, INK, 500)}>{tr("providers.sidebar.addCustomProvider")}</span>
                ) : (
                  <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
                    <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {tr("providers.sidebar.addQuery", { query: trimmedQuery })}
                    </span>
                    <span style={text(11, FAINT)}>{tr("providers.sidebar.customProvider")}</span>
                  </span>
                )}
              </button>
            </div>
          </>
        )}
      </div>
    </nav>
  );
}

