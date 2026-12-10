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
import { memo, useState, type ReactNode } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import { openArtifactInThreadPanel, SidebarResizeHandle, useThreadPanelArtifact, useThreadRightPanel, useThreadSidebarWidth, V1Boundary, V1ThreadRightPanel } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { useTitlebarControlsLeft } from "../shell/titlebarGeometry.ts";
import { RAIL_WIDTH } from "../shell/TopBar.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { artifactsScopeKey, type ArtifactsScopeList } from "../host/artifacts.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { HubCard } from "../bot-home/ConnectHub.tsx";
import { ServerChromeIcon } from "../bot-home/BotChromeChips.tsx";
import { ArtifactKindIcon, ArtifactsIcon } from "./ArtifactIcons.tsx";
import { matchesArtifactQuery, relativeTime } from "./artifactGroups.ts";
import { useArtifactMachines } from "./artifactMachines.ts";
import { ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab, type ArtifactDestination } from "./navigation.ts";
import { useArtifactScopes } from "./useArtifacts.ts";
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

function byProject(artifacts: readonly ArtifactRecord[], query: string): ProjectRows[] {
  const groups = new Map<string | null, ArtifactRecord[]>();
  for (const artifact of artifacts) {
    if (!matchesArtifactQuery(artifact, query)) continue;
    const key = artifact.projectId ?? null;
    const list = groups.get(key);
    if (list) list.push(artifact); else groups.set(key, [artifact]);
  }
  return [...groups.entries()].map(([projectId, list]) => ({ projectId, artifacts: list }));
}

interface MachineSectionProps {
  readonly machine: MachineRef | null;
  /** The machine's list as the feed published it; the same object while it does not change. */
  readonly scope: ArtifactsScopeList | undefined;
  readonly showLabel: boolean;
  readonly query: string;
  /** Minutes since the epoch, for "3 min ago": a section re-renders at most once a minute for it. */
  readonly minute: number;
  /** The artifact open in the page's panel when it is on this machine. */
  readonly activeId: string | null;
  readonly onOpen: (target: ArtifactDestination) => void;
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
}

/** One machine's artifacts. Another machine with nothing to show renders nothing (the footer counts it). */
const MachineSection = memo(function MachineSection(props: MachineSectionProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const { machine, scope } = props;
  const projects = byProject(scope?.artifacts ?? [], props.query)
    .map((p) => ({ ...p, title: p.projectId === null ? null : props.projectTitle(machine, p.projectId) }))
    .sort((a, b) => (a.projectId === null ? 1 : b.projectId === null ? -1 : (a.title ?? a.projectId).localeCompare(b.title ?? b.projectId)));
  const count = projects.reduce((n, p) => n + p.artifacts.length, 0);
  if (machine !== null && count === 0) return null;
  const status = scope?.status ?? "loading";
  const now = props.minute * 60_000;
  const name = machine ? machine.name || machine.nodeId : webT("artifacts.list.thisMachine");
  const label = machine !== null && status === "unavailable" ? webT("artifacts.list.machineOffline", { machine: name }) : name;
  return (
    <section className="artifact-list-machine" data-artifact-machine-group={machine?.nodeId ?? "local"} data-artifact-machine-status={status}>
      {props.showLabel ? <div className="artifact-list-machine-label">{label}</div> : null}
      {count === 0 ? (
        status === "loading" ? <div className="artifact-list-state" role="status">{webT("artifacts.list.loading")}</div>
          : status === "unavailable" ? <div className="artifact-list-state" role="status">{scope?.message ?? webT("artifacts.list.unavailable")}</div>
          : <div className="artifact-list-state">{props.query ? webT("artifacts.list.noMatch") : webT("artifacts.list.empty")}</div>
      ) : projects.map((project) => (
        <div key={project.projectId ?? ""} className="artifact-list-project" data-artifact-project={project.projectId ?? ""}>
          <div className="artifact-list-project-label">{project.projectId === null ? webT("artifacts.list.noProject") : (project.title ?? project.projectId)}</div>
          {project.artifacts.map((artifact) => (
            <button
              key={artifact.artifactId}
              type="button"
              className="artifact-list-row"
              data-artifact-row={artifact.artifactId}
              aria-current={props.activeId === artifact.artifactId ? "true" : undefined}
              onClick={() => props.onOpen({ artifactId: artifact.artifactId, machine, title: artifact.title })}
            >
              <span className="artifact-list-row-icon"><ArtifactKindIcon kind={artifact.kind} /></span>
              <span className="artifact-list-row-text">
                <span className="artifact-list-row-title">{artifact.title}</span>
                <span className="artifact-list-row-meta">{webT("artifacts.list.meta", { version: artifact.latestVersion, when: relativeTime(artifact.updatedAtMs, now, locale) })}</span>
              </span>
            </button>
          ))}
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
  const machines = useArtifactMachines();
  const feed = useArtifactScopes(client, machines);
  const [query, setQuery] = useState("");
  const [row, setRow] = useState<HTMLDivElement | null>(null);
  const controlsLeft = useTitlebarControlsLeft();
  const sidebarWidth = useThreadSidebarWidth({ insetLeft: controlsLeft - RAIL_WIDTH, railWidth: RAIL_WIDTH });
  const panel = useThreadRightPanel(ARTIFACTS_PAGE_PANEL_ID);
  const active = useThreadPanelArtifact(ARTIFACTS_PAGE_PANEL_ID);
  const projectTitle = useLatest(props.projectTitle);
  const onOpen = useLatest((target: ArtifactDestination) => openArtifactInThreadPanel(ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab(target)));
  const shown = feed.remote ? machines : LOCAL_ONLY;
  const minute = Math.floor(props.now().getTime() / 60_000);
  const scopeOf = (machine: MachineRef | null) => feed.scopes[artifactsScopeKey(machine)];
  const total = shown.reduce((n, m) => n + (scopeOf(m)?.artifacts.filter((a) => matchesArtifactQuery(a, query)).length ?? 0), 0);
  const answered = shown.filter((m) => scopeOf(m)?.status === "ready").length;
  const [activeNode, activeId] = active === null ? [null, null] : (active.split("\u0000") as [string, string]);

  let list: ReactNode;
  if (!feed.known) list = <div className="artifact-list-state" role="status">{webT("artifacts.list.loading")}</div>;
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
        minute={minute}
        activeId={(machine?.nodeId ?? "local") === activeNode ? activeId : null}
        onOpen={onOpen}
        projectTitle={projectTitle}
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
          <input
            type="search"
            data-artifacts-search=""
            aria-label={webT("artifacts.list.searchAria")}
            placeholder={webT("artifacts.list.searchPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Escape" && query) { e.preventDefault(); e.stopPropagation(); setQuery(""); } }}
          />
        </div>
        <div className="artifact-list-heading">
          <span>{webT("artifacts.list.heading")}</span>
          {feed.available ? <span className="artifact-list-count" data-artifacts-count="">{total}</span> : null}
        </div>
        <div className="artifact-list-scroll">{list}</div>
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
        <div className="artifact-well-empty" data-artifacts-well-empty="">
          <span className="artifact-well-empty-icon"><ArtifactsIcon size={22} /></span>
          <p className="artifact-well-empty-title">{webT("artifacts.well.title")}</p>
          <p className="artifact-well-empty-body">{webT("artifacts.well.body")}</p>
        </div>
      )}
      <V1Boundary data-right-panel-column="" data-artifacts-page-panel="" style={{ display: "flex", flex: panel.open ? "1 1 0%" : "none", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <V1ThreadRightPanel threadId={ARTIFACTS_PAGE_PANEL_ID} cwd={null} container={row} fullPane />
      </V1Boundary>
    </div>
  );

  return <P.Frame top={props.top} rail={props.rail} sidebar={sidebar} main={main} />;
}
