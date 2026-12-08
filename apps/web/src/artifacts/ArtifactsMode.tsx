// GOAT Artifacts P1-D: the rail's Artifacts destination (mode "artifacts"). The sidebar lists every artifact by
// machine (this one, then the other machines the host reaches) and project, newest first, live from the feed; the
// well shows the chosen one in the viewer. Another machine's artifacts are listed and opened through the connected
// host (P1-C owner serving), never fetched from anywhere else.
import { useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { SidebarResizeHandle, useThreadSidebarWidth, V1BotMarkdown, V1Boundary } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, TITLEBAR_INSET_LEFT } from "../shell/TopBar.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { ArtifactViewer } from "./ArtifactViewer.tsx";
import { ArtifactKindIcon, ArtifactsIcon } from "./ArtifactIcons.tsx";
import { findArtifact, groupArtifacts, relativeTime, type ArtifactMachineGroup } from "./artifactGroups.ts";
import { useArtifactScopes } from "./useArtifacts.ts";
import "./artifacts.css";

export interface ArtifactSelection {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
}

export interface ArtifactsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | null | undefined;
  readonly selected: ArtifactSelection | null;
  readonly onSelect: (selection: ArtifactSelection | null) => void;
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
  readonly now: () => Date;
}

/** This machine, then every other online machine the fleet lists (the host forwards to them when it can). */
export function useArtifactMachines(): readonly (MachineRef | null)[] {
  const fleet = useFleetFeed();
  const local = findLocalFleetMachine(fleet.snapshot)?.status.machine.nodeId ?? null;
  const remote = (fleet.snapshot?.machines ?? [])
    .filter((m) => m.status.machine.nodeId !== local && m.status.state === "online" && m.cached !== true)
    .map((m) => m.status.machine)
    .sort((a, b) => a.name.localeCompare(b.name));
  return [null, ...remote];
}

function ArtifactRows(props: {
  readonly group: ArtifactMachineGroup;
  readonly selected: ArtifactSelection | null;
  readonly onSelect: (selection: ArtifactSelection) => void;
  readonly now: number;
}) {
  const webT = useWebT();
  const locale = useWebLocale();
  const { group } = props;
  return (
    <>
      {group.projects.map((project) => (
        <div key={project.projectId ?? ""} className="artifact-list-project" data-artifact-project={project.projectId ?? ""}>
          <div className="artifact-list-project-label">{project.projectId === null ? webT("artifacts.list.noProject") : (project.title ?? project.projectId)}</div>
          {project.artifacts.map((artifact) => {
            const active = props.selected?.artifactId === artifact.artifactId && (props.selected.machine?.nodeId ?? null) === (group.machine?.nodeId ?? null);
            return (
              <button
                key={artifact.artifactId}
                type="button"
                className="artifact-list-row"
                data-artifact-row={artifact.artifactId}
                aria-current={active ? "true" : undefined}
                onClick={() => props.onSelect({ artifactId: artifact.artifactId, machine: group.machine })}
              >
                <span className="artifact-list-row-icon"><ArtifactKindIcon kind={artifact.kind} /></span>
                <span className="artifact-list-row-text">
                  <span className="artifact-list-row-title">{artifact.title}</span>
                  <span className="artifact-list-row-meta">{webT("artifacts.list.meta", { version: artifact.latestVersion, when: relativeTime(artifact.updatedAtMs, props.now, locale) })}</span>
                </span>
              </button>
            );
          })}
        </div>
      ))}
    </>
  );
}

export function ArtifactsMode(props: ArtifactsModeProps) {
  const client = useClient();
  const webT = useWebT();
  const machines = useArtifactMachines();
  const feed = useArtifactScopes(client, machines);
  const [query, setQuery] = useState("");
  const sidebarWidth = useThreadSidebarWidth({ insetLeft: TITLEBAR_INSET_LEFT, railWidth: RAIL_WIDTH });
  const groups = groupArtifacts(feed, feed.remote ? machines : [null], props.projectTitle, query);
  const now = props.now().getTime();
  const total = groups.reduce((n, g) => n + g.count, 0);

  let list: ReactNode;
  if (!feed.known) list = <div className="artifact-list-state" role="status">{webT("artifacts.list.loading")}</div>;
  else if (!feed.available) list = <div className="artifact-list-state" role="status" data-artifacts-off="">{webT("artifacts.list.off")}</div>;
  else {
    // Other machines with nothing to show stay out of the list; this machine always has its section.
    list = groups.filter((group) => group.machine === null || group.count > 0 || group.status === "unavailable").map((group) => (
      <section key={group.machine?.nodeId ?? "local"} className="artifact-list-machine" data-artifact-machine-group={group.machine?.nodeId ?? "local"}>
        {feed.remote && machines.length > 1 ? (
          <div className="artifact-list-machine-label">{group.machine ? group.machine.name || group.machine.nodeId : webT("artifacts.list.thisMachine")}</div>
        ) : null}
        {group.status === "loading" && group.count === 0 ? <div className="artifact-list-state" role="status">{webT("artifacts.list.loading")}</div>
          : group.status === "unavailable" ? <div className="artifact-list-state" role="status">{group.message ?? webT("artifacts.list.unavailable")}</div>
          : group.count === 0 ? <div className="artifact-list-state">{query ? webT("artifacts.list.noMatch") : webT("artifacts.list.empty")}</div>
          : <ArtifactRows group={group} selected={props.selected} onSelect={props.onSelect} now={now} />}
      </section>
    ));
  }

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
      </nav>
    </P.Sidebar>
  );
  const sidebar = props.wrapSidebar ? props.wrapSidebar(sidebarContent) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle width={sidebarWidth.width} minWidth={sidebarWidth.minWidth} maxWidth={sidebarWidth.maxWidth} onCommitWidth={sidebarWidth.setWidth} onReset={sidebarWidth.resetWidth} />
    </div>
  );

  const selection = props.selected;
  const record = selection ? findArtifact(feed, selection.machine, selection.artifactId) : null;
  const main = selection ? (
    <V1Boundary className="artifact-well" data-artifacts-well="">
      <ArtifactViewer
        key={(selection.machine?.nodeId ?? "") + ":" + selection.artifactId}
        client={client}
        artifact={selection}
        record={record}
        machineLabel={selection.machine ? selection.machine.name || selection.machine.nodeId : null}
        placement="well"
        renderMarkdown={(text) => <V1BotMarkdown text={text} />}
      />
    </V1Boundary>
  ) : (
    <div className="artifact-well-empty" data-artifacts-well-empty="">
      <span className="artifact-well-empty-icon"><ArtifactsIcon size={22} /></span>
      <p className="artifact-well-empty-title">{webT("artifacts.well.title")}</p>
      <p className="artifact-well-empty-body">{webT("artifacts.well.body")}</p>
    </div>
  );

  return <P.Frame top={props.top} rail={props.rail} sidebar={sidebar} main={main} />;
}
