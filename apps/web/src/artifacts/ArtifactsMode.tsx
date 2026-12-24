import { useStableCallback } from "../lib/useLatest.ts";
// GOAT Artifacts P1-D: the rail's Artifacts destination (mode "artifacts"). The sidebar lists every artifact by
// machine (this one, then the other machines the host reaches) and project, newest first, live from the feed. Another
// machine's artifacts are listed and opened through the connected host (P1-C owner serving), never fetched from
// anywhere else.
// ART-UX (owner 2026-12-08): a click opens the artifact in the page's own panel (the thread panel's tabs, Preview/Code/
// Diff and version picker; artifacts/navigation.ts). The page has no chat column, so the open panel fills the whole main
// area (fullPane, owner 2026-12-09) and the empty well shows only while no artifact is open. The machine list is steady: a fixed order (this machine, then by name),
// each machine's section re-renders only when its own list changes, a machine with nothing to show stays out of the
// list instead of appearing and vanishing as it answers or times out, and the footer counts the machines that answered
// as the bot sidebar's Connect Hub counts computers ("Machines 22/24").
import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import { confirmDialog, openArtifactInThreadPanel, replaceArtifactInThreadPanel, SidebarResizeHandle, useThreadPanelArtifact, useThreadRightPanel, useThreadSidebarWidth, V1Boundary, V1ThreadRightPanel } from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { artifactsScopeKey, type ArtifactsScopeList } from "../host/artifacts.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HubCard } from "../bot-home/ConnectHub.tsx";
import { ServerChromeIcon } from "../bot-home/BotChromeChips.tsx";
import { ArtifactKindIcon, ArtifactsIcon, ArtifactStarIcon } from "./ArtifactIcons.tsx";
import { relativeTime } from "./artifactGroups.ts";
import { filterArtifacts, type ArtifactFilters } from "./artifactFilters.ts";
import { useArtifactMachines } from "./artifactMachines.ts";
import { ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab, type ArtifactDestination } from "./navigation.ts";
import { useArtifactScopes } from "./useArtifacts.ts";
import { useMountedPanel } from "../rightPanel/mountedPanels.ts";
import { deleteArtifact, setArtifactStarred } from "./api.ts";
import { ArtifactQuickActions } from "./ArtifactQuickActions.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../surfaces.ts";
import type { HostClient } from "../host/client.ts";
import "./artifacts.css";


export interface ArtifactsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | null | undefined;
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
  readonly now: () => Date;
}

const LOCAL_ONLY: readonly (MachineRef | null)[] = [null];

interface ProjectRows {
  readonly projectId: string | null;
  readonly artifacts: readonly ArtifactRecord[];
}

function byProject(artifacts: readonly ArtifactRecord[], filters: ArtifactFilters): ProjectRows[] {
  const groups: { projectId: string | null; artifacts: ArtifactRecord[] }[] = [];
  for (const artifact of filterArtifacts(artifacts, filters)) {
    const key = artifact.projectId ?? null;
    const previous = groups.at(-1);
    if (previous?.projectId === key) previous.artifacts.push(artifact);
    else groups.push({ projectId: key, artifacts: [artifact] });
  }
  return groups;
}

interface MachineSectionProps {
  readonly machine: MachineRef | null;
  /** The machine's list as the feed published it; the same object while it does not change. */
  readonly scope: ArtifactsScopeList | undefined;
  readonly showLabel: boolean;
  readonly query: string;
  readonly kind: string;
  readonly project: string;
  readonly starred: boolean;
  readonly sort: ArtifactFilters["sort"];
  /** Minutes since the epoch, for "3 min ago": a section re-renders at most once a minute for it. */
  readonly minute: number;
  /** The artifact open in the page's panel when it is on this machine. */
  readonly activeId: string | null;
  /** Shows the artifact in place of the open one; newTab (Cmd/Ctrl-click) opens it in another tab instead. */
  readonly onOpen: (target: ArtifactDestination, newTab?: boolean) => void;
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
  readonly selecting: boolean;
  readonly selected: ReadonlySet<string>;
  readonly onSelect: (key: string, checked: boolean) => void;
  readonly client: HostClient;
  /** The Machine filter selects this machine alone. */
  readonly focused: boolean;
}

function selectionKey(machine: MachineRef | null, id: string): string { return (machine?.nodeId ?? "local") + "\u0000" + id; }

function LoadingArtifacts() {
  const t = useWebT();
  return <div className="artifact-list-state" role="status"><span>{t("artifacts.list.loading")}</span><div className="artifact-list-skeleton" aria-hidden="true"><span /><span /><span /></div></div>;
}

/** One machine's artifacts. Another machine with nothing to show renders nothing (the footer counts it). */
const MachineSection = memo(function MachineSection(props: MachineSectionProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const { machine, scope } = props;
  const filters: ArtifactFilters = { query: props.query, kind: props.kind, project: props.project, starred: props.starred, sort: props.sort };
  const projects = byProject(scope?.artifacts ?? [], filters)
    .map((p) => ({ ...p, title: p.projectId === null ? null : props.projectTitle(machine, p.projectId) }));
  const count = projects.reduce((n, p) => n + p.artifacts.length, 0);
  const status = scope?.status ?? "loading";
  // Another machine with nothing to show stays out of the steady list, except when the Machine filter picked it:
  // then its offline state and Retry show instead of an empty list.
  if (machine !== null && count === 0 && !(props.focused && status === "unavailable")) return null;
  const now = props.minute * 60_000;
  const name = machine ? machine.name || machine.nodeId : webT("artifacts.list.thisMachine");
  const label = machine !== null && status === "unavailable" ? webT("artifacts.list.machineOffline", { machine: name }) : name;
  return (
    <section className="artifact-list-machine" data-artifact-machine-group={machine?.nodeId ?? "local"} data-artifact-machine-status={status}>
      {props.showLabel && machine !== null ? <div className="artifact-list-machine-label">{label}</div> : null}
      {status === "unavailable" ? <div className="artifact-list-state" role="alert">{scope?.message ?? webT("artifacts.list.unavailable")} <button className="artifact-action" type="button" onClick={() => props.client.retryArtifacts(machine)}>{webT("artifacts.offline.retry")}</button></div> : null}
      {count === 0 ? (
        status === "loading" ? <LoadingArtifacts />
          : status === "unavailable" ? null
          : <div className="artifact-list-state">{props.query || props.kind || props.project || props.starred ? webT("artifacts.list.noMatch") : webT("artifacts.list.empty")}</div>
      ) : projects.map((project) => (
        <div key={(project.projectId ?? "") + ":" + (project.artifacts[0]?.artifactId ?? "")} className="artifact-list-project" data-artifact-project={project.projectId ?? ""}>
          {project.artifacts.map((artifact) => <div className="artifact-list-select-row" key={artifact.artifactId}>
            {props.selecting ? <input type="checkbox" data-artifact-select="" aria-label={artifact.title} checked={props.selected.has(selectionKey(machine, artifact.artifactId))} onChange={(e) => props.onSelect(selectionKey(machine, artifact.artifactId), e.target.checked)} /> : null}
            <button
              type="button"
              className="artifact-list-row"
              data-artifact-row={artifact.artifactId}
              aria-current={props.activeId === artifact.artifactId ? "true" : undefined}
              onClick={(event) => props.onOpen({ artifactId: artifact.artifactId, machine, title: artifact.title }, event.metaKey || event.ctrlKey)}
            >
              <span className="artifact-list-row-icon"><ArtifactKindIcon kind={artifact.kind} /></span>
              <span className="artifact-list-row-text">
                <span className="artifact-list-row-title-line"><span className="artifact-list-row-title">{artifact.title}</span>{artifact.starred ? <span className="artifact-star-indicator" data-artifact-star-indicator=""><ArtifactStarIcon filled size={12} /></span> : null}</span>
                <span className="artifact-list-row-meta">{webT("artifacts.list.meta", { version: artifact.latestVersion, when: relativeTime(artifact.updatedAtMs, now, locale) })}</span>
              </span>
            </button>
            {!props.selecting ? <ArtifactQuickActions client={props.client} artifact={artifact} machine={machine} confirmDelete={confirmDialog} /> : null}
          </div>)}
        </div>
      ))}
    </section>
  );
});

/** A function that keeps its identity while always calling the latest one (memoized sections keep their props). */
function useLatest<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  return useStableCallback(fn);
}

export function ArtifactsMode(props: ArtifactsModeProps) {
  const client = useClient();
  const webT = useWebT();
  const locale = useWebLocale();
  const machines = useArtifactMachines();
  const fleet = useFleetFeed();
  const feed = useArtifactScopes(client, machines);
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState("");
  const [project, setProject] = useState("");
  const [machineKey, setMachineKey] = useState("");
  const [starred, setStarred] = useState(false);
  const [filterOpen, setFilterOpen] = useState(false);
  const [sort, setSort] = useState<ArtifactFilters["sort"]>("updated");
  const [selecting, setSelecting] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [bulkBusy, setBulkBusy] = useState(false);
  const [bulkConfirming, setBulkConfirming] = useState(false);
  const bulkConfirmingRef = useRef(false);
  const [bulkError, setBulkError] = useState<string | null>(null);
  const [row, setRow] = useState<HTMLDivElement | null>(null);
  const titlebarLayout = useTitlebarLeftLayout();
  const sidebarWidth = useThreadSidebarWidth({ insetLeft: titlebarLayout.insetLeft, railWidth: RAIL_WIDTH });
  const panel = useThreadRightPanel(ARTIFACTS_PAGE_PANEL_ID);
  useMountedPanel(ARTIFACTS_PAGE_PANEL_ID);
  const active = useThreadPanelArtifact(ARTIFACTS_PAGE_PANEL_ID);
  const projectTitle = useLatest(props.projectTitle);
  const onOpen = useLatest((target: ArtifactDestination, newTab = false) => (newTab ? openArtifactInThreadPanel : replaceArtifactInThreadPanel)(ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab(target)));
  const allMachines = feed.remote ? machines : LOCAL_ONLY;
  const initialized = useRef(false);
  // oxlint-disable-next-line goat/react-effect-budget -- Open the newest available record once all initial machine lists have answered.
  useEffect(() => {
    if (initialized.current || !feed.known || !feed.available) return;
    if (active || panel.open) { initialized.current = true; return; }
    if (feed.remote && !fleet.snapshot && !fleet.unavailable) return;
    if (allMachines.some((machine) => !feed.scopes[artifactsScopeKey(machine)] || feed.scopes[artifactsScopeKey(machine)]?.status === "loading")) return;
    initialized.current = true;
    const newest = allMachines.flatMap((machine) => (feed.scopes[artifactsScopeKey(machine)]?.artifacts ?? []).map((artifact) => ({ machine, artifact })))
      .sort((a, b) => b.artifact.updatedAtMs - a.artifact.updatedAtMs)[0];
    if (newest) onOpen({ artifactId: newest.artifact.artifactId, machine: newest.machine, title: newest.artifact.title });
  }, [active, allMachines, feed, fleet.snapshot, fleet.unavailable, onOpen, panel.open]);
  const shown = allMachines.filter((machine) => !machineKey || (machine?.nodeId ?? "local") === machineKey);
  const minute = Math.floor(props.now().getTime() / 60_000);
  const scopeOf = (machine: MachineRef | null) => feed.scopes[artifactsScopeKey(machine)];
  const recent = allMachines.flatMap((machine) => (scopeOf(machine)?.artifacts ?? []).map((artifact) => ({ machine, artifact })))
    .sort((a, b) => b.artifact.updatedAtMs - a.artifact.updatedAtMs).slice(0, 6);
  const onSelect = useLatest((key: string, checked: boolean) => setSelected((old) => { const next = new Set(old); if (checked) next.add(key); else next.delete(key); return next; }));
  const chosen = allMachines.flatMap((machine) => (scopeOf(machine)?.artifacts ?? []).filter((artifact) => selected.has(selectionKey(machine, artifact.artifactId))).map((artifact) => ({ machine, artifact })));
  const bulkAction = async (
    action: "delete" | "star",
    targets: readonly { readonly machine: MachineRef | null; readonly artifact: ArtifactRecord }[] = chosen,
  ) => {
    if (bulkBusy || targets.length === 0) return;
    setBulkBusy(true); setBulkError(null);
    const answers = await Promise.all(targets.map(async ({ machine, artifact }) => ({ machine, artifact, answer: action === "delete"
      ? await deleteArtifact(client, { machine, artifactId: artifact.artifactId }, artifact.latestVersion, "ui-artifact-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + Math.random()))
      : await setArtifactStarred(client, { machine, artifactId: artifact.artifactId }, true) })));
    const succeededKeys = new Set(answers.flatMap(({ answer, machine, artifact }) => answer.ok ? [selectionKey(machine, artifact.artifactId)] : []));
    const failures = answers.flatMap(({ answer, machine, artifact }) => answer.ok ? [] : [{ key: selectionKey(machine, artifact.artifactId), message: answer.message }]);
    setSelected((old) => {
      const next = new Set(old);
      for (const key of succeededKeys) next.delete(key);
      return next;
    });
    setBulkError(failures.length ? failures.map((failure) => failure.message).join("; ") : null);
    setBulkBusy(false);
  };
  const confirmBulkDelete = () => {
    if (bulkBusy || bulkConfirmingRef.current || chosen.length === 0) return;
    const snapshot = chosen;
    bulkConfirmingRef.current = true;
    setBulkConfirming(true);
    void confirmDialog(
      webT("artifacts.bulk.confirm", { count: snapshot.length }) + "\n\n" + webT("artifacts.actions.savedFilesRemain"),
      { variant: "destructive", initialFocus: "cancel" },
    )
      .then((accepted) => (accepted ? bulkAction("delete", snapshot) : undefined))
      .finally(() => {
        bulkConfirmingRef.current = false;
        setBulkConfirming(false);
      });
  };
  const filters: ArtifactFilters = { query, kind, project, starred, sort };
  const total = shown.reduce((n, m) => n + filterArtifacts(scopeOf(m)?.artifacts ?? [], filters).length, 0);
  const projects = [...new Set(allMachines.flatMap((machine) => (scopeOf(machine)?.artifacts ?? []).flatMap((artifact) => artifact.projectId ? [artifact.projectId] : [])))].sort();
  const answered = shown.filter((m) => scopeOf(m)?.status === "ready").length;
  const [activeNode, activeId] = active === null ? [null, null] : (active.split("\u0000") as [string, string]);

  let list: ReactNode;
  if (!feed.known) list = <LoadingArtifacts />;
  else if (!feed.available) list = <div className="artifact-list-state" role="status" data-artifacts-off="">{webT("artifacts.list.off")}</div>;
  else {
    const showLabel = feed.remote && machines.length > 1;
    list = shown.map((machine) => (
      <MachineSection
        key={machine?.nodeId ?? "local"}
        machine={machine}
        scope={scopeOf(machine)}
        showLabel={showLabel}
        query={query}
        kind={kind}
        project={project}
        starred={starred}
        sort={sort}
        minute={minute}
        activeId={(machine?.nodeId ?? "local") === activeNode ? activeId : null}
        onOpen={onOpen}
        projectTitle={projectTitle}
        selecting={selecting}
        selected={selected}
        onSelect={onSelect}
        client={client}
        focused={machineKey !== ""}
      />
    ));
  }

  const footer = feed.available && shown.length > 1 ? (
    <HubCard
      label={webT("artifacts.list.machinesAria")}
      dataAttr="data-artifacts-machines-footer"
      lines={[{
        id: "machines",
        iconKind: "computer",
        icon: <ServerChromeIcon size={15} />,
        label: webT("artifacts.list.machines"),
        status: { text: webT("artifacts.list.machinesAnswered", { answered, total: shown.length }), dot: answered > 0 ? "on" : "unknown" },
        a11y: webT("artifacts.list.machinesStatus"),
      }]}
    />
  ) : null;

  const sidebarContent = (
    <P.Sidebar>
      <nav data-artifacts-sidebar="" aria-label={webT("artifacts.list.aria")} className="artifact-list">
        <div className="artifact-list-search">
          <svg className="artifact-search-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7" /><path d="m16 16 4 4" /></svg>
          <input
            type="search"
            data-artifacts-search=""
            aria-label={webT("artifacts.list.searchAria")}
            placeholder={webT("artifacts.list.searchPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Escape" && query && !isImeComposingEvent(e)) { consumeEscape(e); setQuery(""); } }}
          />
          <button type="button" className="artifact-filter-star" aria-label={webT("artifacts.filters.starred")} aria-pressed={starred} onClick={() => setStarred(!starred)}><ArtifactStarIcon filled={starred} /></button>
          <Popover open={filterOpen} onOpenChange={setFilterOpen}>
          <PopoverTrigger className="artifact-filter-trigger" aria-label={webT("artifacts.filters.label")}><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M4 5h16l-6.5 7v6l-3 1v-7z" /></svg>{kind || project || machineKey || starred || sort !== "updated" ? <span data-artifact-filter-badge="" /> : null}</PopoverTrigger>
          <PopoverPopup className="artifact-filter-popover" padding="none" align="end" aria-label={webT("artifacts.filters.label")}>
          <div className="artifact-list-filters">
          <div className="artifact-filter-label">{webT("artifacts.filters.kind")}</div>
          <div className="artifact-kind-filters" role="group" aria-label={webT("artifacts.filters.kind")}>
            {(["", "html", "markdown", "svg", "mermaid", "chart_json", "code"] as const).map((value) => <button type="button" key={value} data-artifact-kind-filter={value} aria-pressed={kind === value} onClick={() => setKind(value)}><span>{webT(value ? `artifacts.filterKind.${value}` : "artifacts.filterKind.all")}</span>{kind === value ? <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden="true"><path d="m5 12 4 4L19 6" /></svg> : null}</button>)}
          </div>
          <label className="artifact-filter-row"><span>{webT("artifacts.filters.project")}</span>
          <select aria-label={webT("artifacts.filters.project")} value={project} onChange={(e) => setProject(e.target.value)}>
            <option value="">{webT("artifacts.filterKind.all")}</option>
            {projects.map((value) => <option key={value} value={value}>{value}</option>)}
          </select></label>
          {allMachines.length > 1 ? <label className="artifact-filter-row"><span>{webT("artifacts.filters.machine")}</span><select aria-label={webT("artifacts.filters.machine")} value={machineKey} onChange={(e) => setMachineKey(e.target.value)}>
            <option value="">{webT("artifacts.filterKind.all")}</option>
            {allMachines.map((machine) => <option key={machine?.nodeId ?? "local"} value={machine?.nodeId ?? "local"}>{machine?.name || machine?.nodeId || webT("artifacts.list.thisMachine")}</option>)}
          </select></label> : null}
          <label className="artifact-filter-row"><span>{webT("artifacts.filters.sort")}</span>
          <select aria-label={webT("artifacts.filters.sort")} value={sort} onChange={(e) => setSort(e.target.value as ArtifactFilters["sort"])}>
            {(["updated", "created", "title", "kind"] as const).map((value) => <option key={value} value={value}>{webT(`artifacts.filters.${value}`)}</option>)}
          </select></label>
          {query || kind || project || machineKey || starred || sort !== "updated" ? <button className="artifact-filter-reset" type="button" onClick={() => { setQuery(""); setKind(""); setProject(""); setMachineKey(""); setStarred(false); setSort("updated"); }}>{webT("artifacts.filters.reset")}</button> : null}
          </div></PopoverPopup></Popover>
        </div>
        <div className="artifact-list-heading">
          <span>{webT("artifacts.list.heading")}</span>
          {feed.available ? <span className="artifact-list-count" data-artifacts-count="">{total}</span> : null}
          <button type="button" data-artifacts-select-mode="" onClick={() => { setSelecting(!selecting); setSelected(new Set()); }}>{webT(selecting ? "artifacts.actions.cancel" : "artifacts.bulk.select")}</button>
        </div>
        <div className="artifact-list-scroll">{list}</div>
        {selecting ? <div className="artifact-bulk-bar">
          <button type="button" data-artifacts-bulk-delete="" disabled={bulkBusy || bulkConfirming || chosen.length === 0} onClick={() => void confirmBulkDelete()}>{webT("artifacts.bulk.delete", { count: chosen.length })}</button>
          <button type="button" disabled={bulkBusy || chosen.length === 0} onClick={() => void bulkAction("star")}>{webT("artifacts.actions.star")}</button>
          <button type="button" onClick={() => setSelected(new Set())}>{webT("artifacts.bulk.clear")}</button>
          {bulkError ? <p role="alert">{bulkError}</p> : null}
        </div> : null}
        {footer ? <div className="artifact-list-footer">{footer}</div> : null}
      </nav>
    </P.Sidebar>
  );
  const sidebar = props.wrapSidebar ? props.wrapSidebar(sidebarContent) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle width={sidebarWidth.width} minWidth={sidebarWidth.minWidth} maxWidth={sidebarWidth.maxWidth} onCommitWidth={sidebarWidth.setWidth} onReset={sidebarWidth.resetWidth} />
    </div>
  );

  const main = (
    <div data-workspace-row="" data-artifacts-page-row="" ref={setRow} className="artifact-page-row">
      {panel.open ? null : (
        recent.length ? <div className="artifact-recent" data-artifacts-recent="">
          <h2>{webT("artifacts.well.recent")}</h2>
          {/* The sidebar row's grammar: kind, title over its version and age, and the machine when it is another one. */}
          {recent.map(({ machine, artifact }) => <button type="button" className="artifact-recent-row" key={selectionKey(machine, artifact.artifactId)} onClick={(event) => onOpen({ artifactId: artifact.artifactId, machine, title: artifact.title }, event.metaKey || event.ctrlKey)}>
            <span className="artifact-list-row-icon"><ArtifactKindIcon kind={artifact.kind} /></span>
            <span className="artifact-list-row-text">
              <span className="artifact-list-row-title">{artifact.title}</span>
              <span className="artifact-list-row-meta">{webT("artifacts.list.meta", { version: artifact.latestVersion, when: relativeTime(artifact.updatedAtMs, minute * 60_000, locale) })}</span>
            </span>
            {machine ? <span className="artifact-recent-machine">{machine.name || machine.nodeId}</span> : null}
          </button>)}
        </div> : <div className="artifact-well-empty" data-artifacts-well-empty="">
          <span className="artifact-well-empty-icon"><ArtifactsIcon size={22} /></span>
          <p className="artifact-well-empty-title">{webT("artifacts.list.empty")}</p>
          <p className="artifact-well-empty-body">{webT("artifacts.well.body")}</p>
        </div>
      )}
      <V1Boundary data-right-panel-column="" data-artifacts-page-panel="" style={{ display: "flex", flex: panel.open ? "1 1 0%" : "none", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <V1ThreadRightPanel threadId={ARTIFACTS_PAGE_PANEL_ID} cwd={null} container={row} fullPane ownsDesktopTitleBar={false} />
      </V1Boundary>
    </div>
  );

  return <P.Frame top={props.top} rail={props.rail} sidebar={sidebar} main={main} />;
}
