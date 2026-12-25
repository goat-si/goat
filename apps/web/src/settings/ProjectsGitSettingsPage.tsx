// Settings › Projects & Git (Workspace group): strict 720px single-column stack combining
// Tracked Projects (1-col list + `>` drill-down to ProjectDetails) and Source Control / Worktrees
// (canonical `newWorktreesStartFromOrigin` + forge providers).
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient } from "../host/HostProvider.tsx";
import { useHostConnectionEpoch } from "../host/useHostConnectionEpoch.ts";
import { useHostProjects, useRetryHostProjects } from "../host/useHostProjects.ts";
import "../i18n/groups/codexImport.ts";
import { t, useWebT } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { ProjectDetails } from "./ProjectsSettingsPage.tsx";
import { projectSettingsToast } from "../surfaces.ts";
import { SettingsDrilldownRow, SettingsPageShell, SettingsSkeleton, SettingsSubpageBackButton } from "./SettingsPageShell.tsx";
import { SettingsScopeSentence, useSettingsMachineScope } from "./settingsScope.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { AddProjectCard } from "./projects/AddProjectCard.tsx";
import { ProjectIconBadge } from "./projects/ProjectIconBadge.tsx";
import { sortProjectsForPicker } from "./projects/projectHelpers.ts";
import { CARD_STYLE, CardHeader, PRIMARY_BUTTON, SECONDARY_BUTTON, StatusPill } from "./projects/styles.tsx";

export interface ProjectsGitSettingsMainProps {
  readonly projectId: string | null;
  readonly onSelectProject: (projectId: string | null) => void;
}

/** #7315: the Codex folder of the machine this page shows; the dialog and the import are their own chunk. */
function importFromCodex(client: ReturnType<typeof useClient>, machine: MachineRef | null): void {
  void import("../codex-import/CodexImportDialog.tsx").then(
    (chunk) => chunk.openCodexImport(client, machine),
    () => projectSettingsToast("error", t("codexImport.title"), t("app.chunkLoadFailed")),
  );
}

export function ProjectsGitSettingsMain({ projectId, onSelectProject }: ProjectsGitSettingsMainProps) {
  const webT = useWebT();
  const client = useClient();
  const scopeCtx = useSettingsMachineScope();
  const scope = scopeCtx?.scope ?? null;
  const isRemoteEnv = scope?.kind === "environment" && !scope.isLocal;
  const remoteMachine = isRemoteEnv && scope.online ? scope.remoteMachine : null;
  const projectsEnabled =
    scope === null ||
    (scope.kind === "environment" && (scope.isLocal || (scope.online && scope.remoteMachine !== null)));
  const feed = useHostProjects(remoteMachine, { enabled: projectsEnabled });
  const retryProjects = useRetryHostProjects();
  const connected = useHostConnectionEpoch(client) >= 0;
  // An unanswered list is not an empty one.
  const listUnknown = projectsEnabled && feed.loaded === false;
  const scopeLoading = scope?.kind === "loading";
  const scopeUnavailable =
    scope === null
      ? null
      : scope.kind === "unavailable"
        ? scope.message
        : scope.kind === "loading"
          ? null
          : scope.kind === "all"
            ? webT("settings.computerUse.liveAccess.allEnvironments")
            : !scope.isLocal && !scope.online
              ? webT(scope.machine?.state === "switched_off" ? "settings.scope.switchedOff" : "settings.scope.offline")
              : null;
  const unavailable = scopeUnavailable ?? feed.unavailable;
  const projects = projectsEnabled ? feed.projects : [];
  const canDrillDown = !isRemoteEnv && projectsEnabled;
  const [adding, setAdding] = useState(false);

  const sortedProjects = sortProjectsForPicker(projects);
  const allScriptIds = projects.flatMap((item) => item.scripts.map((script) => script.id));
  const selectedProject =
    canDrillDown && projectId ? (sortedProjects.find((p) => p.id === projectId) ?? null) : null;

  const handleCreated = (createdId: string) => {
    setAdding(false);
    if (canDrillDown) onSelectProject(createdId);
  };

  // Drill-down: Single Project Details in 720px single column (local host only; update/delete are not relayed yet)
  if (selectedProject) {
    return (
      <SettingsPageShell dataPage="projects-git">
        <SettingsSubpageBackButton
          pageLabel={webT("settings.section.projectsGit")}
          onBack={() => onSelectProject(null)}
          dataAttr="projects-git"
        />
        <ProjectDetails
          key={selectedProject.id}
          project={selectedProject}
          allScriptIds={allScriptIds}
          onRemoved={() => onSelectProject(null)}
        />
      </SettingsPageShell>
    );
  }

  // Top-level: 720px single-column vertical stack (Tracked Projects + Source Control & Worktrees)
  return (
    <div
      data-settings-page="projects-git"
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 18,
          marginInline: "auto",
          maxWidth: 720,
          padding: "28px 28px 0",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 16, flexWrap: "wrap" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.section.projectsGit")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.lead.projectsGit")}</p>
          </div>
          {!unavailable && projectsEnabled ? (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <button type="button" data-projects-import-codex="" onClick={() => importFromCodex(client, remoteMachine)} style={SECONDARY_BUTTON}>
                {webT("codexImport.title")}
              </button>
              <button
                type="button"
                data-projects-add-toggle=""
                onClick={() => setAdding((open) => !open)}
                style={adding ? SECONDARY_BUTTON : PRIMARY_BUTTON}
              >
                {adding ? webT("settings.projects.close") : webT("settings.projects.addProject")}
              </button>
            </div>
          ) : null}
        </header>

        <SettingsScopeSentence compact />

        {adding && !unavailable && projectsEnabled ? (
          <AddProjectCard
            key={remoteMachine?.nodeId ?? "local"}
            machine={remoteMachine}
            onCreated={handleCreated}
            onCancel={() => setAdding(false)}
          />
        ) : null}

        <section aria-label={webT("settings.projects.title")} data-projects-list-card="" style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.projects.title")}
            description={webT("settings.projects.subtitle")}
            action={
              sortedProjects.length > 0 ? (
                <span style={text(12, FAINT)}>
                  {sortedProjects.length === 1
                    ? webT("settings.projects.countOne", { count: sortedProjects.length })
                    : webT("settings.projects.countOther", { count: sortedProjects.length })}
                </span>
              ) : undefined
            }
          />
          {listUnknown && !unavailable && !connected ? (
            <div role="status" data-projects-offline="" style={text(13, MUTED)}>{webT("context.offline")}</div>
          ) : scopeLoading || (listUnknown && !unavailable) ? (
            <SettingsSkeleton compact rows={2} label={scope?.label ?? webT("settings.projects.title")} />
          ) : unavailable ? (
            <div role="alert" style={{ ...text(13, MUTED), alignItems: "center", display: "flex", gap: 12, justifyContent: "space-between" }}>
              <span>{unavailable}</span>
              {scopeUnavailable === null && !isRemoteEnv ? (
                <button type="button" data-projects-retry="" onClick={retryProjects} style={SECONDARY_BUTTON}>{webT("settings.projects.retry")}</button>
              ) : null}
            </div>
          ) : sortedProjects.length === 0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 10, alignItems: "flex-start" }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <div style={text(14, INK, 500)}>{webT("settings.projects.emptyTitle")}</div>
                <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.projects.emptyDescription")}</p>
              </div>
              {projectsEnabled && !adding ? (
                <button
                  type="button"
                  data-projects-empty-add=""
                  onClick={() => setAdding(true)}
                  style={PRIMARY_BUTTON}
                >
                  {webT("settings.projects.addProject")}
                </button>
              ) : null}
            </div>
          ) : (
            <div data-projects-list="" style={{ display: "flex", flexDirection: "column" }}>
              {isRemoteEnv ? (
                <p data-projects-remote-hint="" style={{ ...text(12, MUTED), margin: 0, paddingBottom: 8 }}>
                  {webT("settings.projects.remoteListHint", { machine: scope.label })}
                </p>
              ) : null}
              {sortedProjects.map((project, index) =>
                canDrillDown ? (
                  <SettingsDrilldownRow
                    key={project.id}
                    first={index === 0}
                    dataAttr={{ "data-project-row": project.id }}
                    leading={<ProjectIconBadge title={project.title} icon={project.projectIcon} size={28} />}
                    title={project.title}
                    subtitle={project.workspaceRoot}
                    trailing={
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                        {project.pinnedAt ? <StatusPill label={webT("settings.projects.pinned")} tone="muted" /> : null}
                        {project.archivedAt ? <StatusPill label={webT("settings.projects.archived")} tone="muted" /> : null}
                      </span>
                    }
                    onClick={() => onSelectProject(project.id)}
                  />
                ) : (
                  <div
                    key={project.id}
                    data-project-row={project.id}
                    style={{
                      alignItems: "center",
                      borderTop: index === 0 ? "none" : `1px solid ${LINE}`,
                      display: "flex",
                      gap: 12,
                      paddingBlock: 11,
                    }}
                  >
                    <ProjectIconBadge title={project.title} icon={project.projectIcon} size={28} />
                    <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {project.title}
                      </span>
                      <span style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {project.workspaceRoot}
                      </span>
                    </div>
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                      {project.pinnedAt ? <StatusPill label={webT("settings.projects.pinned")} tone="muted" /> : null}
                      {project.archivedAt ? <StatusPill label={webT("settings.projects.archived")} tone="muted" /> : null}
                    </span>
                  </div>
                ),
              )}
            </div>
          )}
        </section>
      </div>

      {/* Canonical Source Control & Worktrees section (hosts the single copy of newWorktreesStartFromOrigin) */}
      <section id="source-control" style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
        <SourceControlSettingsMain hideScopeSentence embedded />
      </section>
    </div>
  );
}
