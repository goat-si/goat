// Settings › Projects & Git (Workspace group): strict 720px single-column stack combining
// Tracked Projects (1-col list + `>` drill-down to ProjectDetails) and Source Control / Worktrees
// (canonical `newWorktreesStartFromOrigin` + forge providers).
import { useState } from "react";
import { useHostProjects } from "../host/useHostProjects.ts";
import { useWebT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { ProjectDetails } from "./ProjectsSettingsPage.tsx";
import { SettingsDrilldownRow, SettingsPageShell, SettingsSubpageBackButton } from "./SettingsPageShell.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { AddProjectCard } from "./projects/AddProjectCard.tsx";
import { ProjectIconBadge } from "./projects/ProjectIconBadge.tsx";
import { sortProjectsForPicker } from "./projects/projectHelpers.ts";
import { CARD_STYLE, CardHeader, PRIMARY_BUTTON, SECONDARY_BUTTON, StatusPill } from "./projects/styles.tsx";

export interface ProjectsGitSettingsMainProps {
  readonly projectId: string | null;
  readonly onSelectProject: (projectId: string | null) => void;
}

export function ProjectsGitSettingsMain({ projectId, onSelectProject }: ProjectsGitSettingsMainProps) {
  const webT = useWebT();
  const { projects, unavailable } = useHostProjects();
  const [adding, setAdding] = useState(false);

  const sortedProjects = sortProjectsForPicker(projects);
  const allScriptIds = projects.flatMap((item) => item.scripts.map((script) => script.id));
  const selectedProject = projectId ? (sortedProjects.find((p) => p.id === projectId) ?? null) : null;

  const handleCreated = (createdId: string) => {
    setAdding(false);
    onSelectProject(createdId);
  };

  // Drill-down: Single Project Details in 720px single column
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
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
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
          {!unavailable ? (
            <button
              type="button"
              data-projects-add-toggle=""
              onClick={() => setAdding((open) => !open)}
              style={adding ? SECONDARY_BUTTON : PRIMARY_BUTTON}
            >
              {adding ? webT("settings.projects.close") : webT("settings.projects.addProject")}
            </button>
          ) : null}
        </header>

        {adding && !unavailable ? (
          <AddProjectCard onCreated={handleCreated} onCancel={() => setAdding(false)} />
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
          {unavailable ? (
            <div role="alert" style={text(13, MUTED)}>
              {unavailable}
            </div>
          ) : sortedProjects.length === 0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={text(14, INK, 500)}>{webT("settings.projects.emptyTitle")}</div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.projects.emptyDescription")}</p>
            </div>
          ) : (
            <div data-projects-list="" style={{ display: "flex", flexDirection: "column" }}>
              {sortedProjects.map((project, index) => (
                <SettingsDrilldownRow
                  key={project.id}
                  first={index === 0}
                  dataAttr={{ "data-project-row": project.id }}
                  leading={<ProjectIconBadge title={project.title} icon={project.projectIcon} size={28} />}
                  title={project.title}
                  subtitle={project.workspaceRoot}
                  trailing={
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                      {project.pinnedAt ? <StatusPill label={webT("settings.projects.pinned")} tone="info" dot /> : null}
                      {project.archivedAt ? <StatusPill label={webT("settings.projects.archived")} tone="warn" dot /> : null}
                    </span>
                  }
                  onClick={() => onSelectProject(project.id)}
                />
              ))}
            </div>
          )}
        </section>
      </div>

      {/* Canonical Source Control & Worktrees section (hosts the single copy of newWorktreesStartFromOrigin) */}
      <section id="source-control" style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
        <SourceControlSettingsMain />
      </section>
    </div>
  );
}
