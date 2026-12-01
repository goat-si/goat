// Single-host adaptation of v1 ProjectSettingsPanel and ProjectDefaultsSettings (916b5ccc1b2).
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Project } from "@goat2/contracts-rs";
import { useClient } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import type { CommandBody } from "../host/wire.ts";
import { defaultSelection, ModelChip } from "../providers/ModelChip.tsx";
import { useProviderEntries } from "../providers/context.tsx";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { confirmDialog, projectSettingsToast, projectTitleNeedsUpdate } from "@v1/surfaces";

export function projectRemovalQuestion(name: string): string {
  return `Remove project "${name}" and delete its threads?\n\nAny archived threads are deleted from GOAT. Provider sessions are kept.\n\nThis removes only the project entries, not the files on disk.\n\nThis action cannot be undone.`;
}

const button = { background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) };
function Row({ label, description, children }: { label: string; description: string; children: ReactNode }) {
  return <div style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", borderBottom: "1px solid var(--goat2-line, #eee)" }}>
    <div style={{ flex: 1, minWidth: 0 }}><div style={text(13, INK, 500)}>{label}</div><div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{description}</div></div>{children}
  </div>;
}

function ProjectDetails({ project }: { project: Project }) {
  const client = useClient();
  const entries = useProviderEntries();
  const [name, setName] = useState(project.title);
  const [busy, setBusy] = useState(false);
  const nameEdited = useRef(false);
  useEffect(() => setName(project.title), [project.id, project.title]);
  const run = async (body: CommandBody, title: string) => {
    setBusy(true);
    try {
      const result = await client.command(body);
      if (!result.ok) { projectSettingsToast("error", title, result.error?.message ?? "An error occurred."); return false; }
      return true;
    } catch (error) {
      projectSettingsToast("error", title, error instanceof Error ? error.message : "An error occurred.");
      return false;
    } finally { setBusy(false); }
  };
  const rename = async () => {
    const title = name.trim();
    const edited = nameEdited.current;
    nameEdited.current = false;
    if (!title) { setName(project.title); projectSettingsToast("warning", "Project title cannot be empty"); return; }
    if (!projectTitleNeedsUpdate(project.title, project.hasCustomTitle ?? false, title, edited)) return;
    if (!await run({ type: "update_project", projectId: project.id, title }, "Failed to rename project")) setName(project.title);
  };
  const selection = project.defaultModelSelection ?? defaultSelection(entries);
  return <section aria-label={`${project.title} settings`}>
    <h2 style={{ ...text(15, INK, 600), margin: "24px 0 4px" }}>{project.title}</h2>
    <Row label="Name" description="The shared name for this project in the sidebar and thread lists.">
      <input aria-label="Project name" value={name} disabled={busy} onChange={(e) => { nameEdited.current = true; setName(e.target.value); }} onBlur={() => void rename()} onKeyDown={(e) => { if (e.nativeEvent.isComposing || e.keyCode === 229) return; if (e.key === "Enter") e.currentTarget.blur(); }} style={{ background: "var(--goat2-surface, white)", color: INK, border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, padding: 6, width: 180 }} />
    </Row>
    <Row label="Workspace folder" description={project.workspaceRoot}>
      {window.goat2Desktop?.revealInFinder ? <button style={button} onClick={() => void window.goat2Desktop!.revealInFinder!(project.workspaceRoot).catch((error: unknown) => projectSettingsToast("error", "Failed to open folder", error instanceof Error ? error.message : "An error occurred."))}>Open in Finder</button> : <span style={text(12, FAINT)}>Available in desktop app</span>}
    </Row>
    <Row label="Model" description="Model for new threads in this project.">
      {selection ? <div style={{ display: "flex", gap: 6, alignItems: "center" }}>{!project.defaultModelSelection && <span style={text(12, FAINT)}>Automatic</span>}<ModelChip label="Project" variant="field" disabled={busy} selection={selection} onChange={(value) => void run({ type: "update_project", projectId: project.id, defaultModelSelection: { instanceId: value.instanceId, model: value.model, ...(value.options?.length ? { options: value.options } : {}) } }, "Default model not saved")} />{project.defaultModelSelection && <button style={button} disabled={busy} onClick={() => void run({ type: "update_project", projectId: project.id, defaultModelSelection: null }, "Default model not saved")}>Reset</button>}</div> : <span style={text(12, FAINT)}>No providers available</span>}
    </Row>
    <Row label="Archive" description={project.archivedAt ? "Hidden from project pickers. Threads and files are kept." : "Hides the project from project pickers. Threads and files are kept."}>
      <button style={button} disabled={busy} onClick={() => void run({ type: "update_project", projectId: project.id, archived: !project.archivedAt }, "Failed to update project")}>{project.archivedAt ? "Unarchive" : "Archive"}</button>
    </Row>
    <h3 style={{ ...text(13, INK, 600), margin: "24px 0 0" }}>Danger</h3>
    <Row label="Remove project" description="Deletes the project entry and its threads. Files on disk are not touched.">
      <button style={{ ...button, color: "var(--goat2-danger-text, #b42318)" }} disabled={busy} onClick={() => void confirmDialog(projectRemovalQuestion(project.title), { variant: "destructive" }).then((confirmed) => { if (confirmed) void run({ type: "delete_project", projectId: project.id, force: true }, `Failed to remove "${project.title}"`); })}>Remove</button>
    </Row>
  </section>;
}

export function ProjectsSettingsMain({ projectId = null, onSelect }: { projectId?: string | null; onSelect?: (projectId: string) => void } = {}) {
  const { projects, unavailable } = useHostProjects();
  const [localSelected, setLocalSelected] = useState<string | null>(projectId);
  useEffect(() => {
    if (projectId !== null) setLocalSelected(projectId);
  }, [projectId]);
  const selected = onSelect ? projectId : localSelected;
  const project = projects.find((p) => p.id === selected) ?? projects[0];
  return <div data-settings-page="projects" style={{ background: "var(--goat2-canvas, white)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
    <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px" }}>
      <h1 style={{ ...text(20, INK, 600), margin: "0 0 16px" }}>Projects</h1>
      {unavailable ? <div role="alert" style={text(13, MUTED)}>{unavailable}</div> : projects.length === 0 ? <p style={text(13, MUTED)}>No projects yet.</p> : <>
        <label style={text(13, INK, 500)}>Project <select aria-label="Project" value={project?.id ?? ""} onChange={(e) => { if (onSelect) onSelect(e.target.value); else setLocalSelected(e.target.value); }} style={{ marginLeft: 10, padding: 6, maxWidth: "70%", background: "var(--goat2-surface, white)", color: INK, border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6 }}>{projects.map((p) => <option key={p.id} value={p.id}>{p.title}{p.archivedAt ? " (Archived)" : ""}</option>)}</select></label>
        {project && <ProjectDetails key={project.id} project={project} />}
      </>}
    </div>
  </div>;
}
