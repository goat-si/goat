// Calm GOAT 2 Settings > Projects page wired to all host-backed project contracts & commands.
import { useEffect, useRef, useState } from "react";
import type {
  DirectoryBrowseEntry,
  KnownProjectIcon,
  Project,
  ProjectScript,
  ThreadEnvModeKnown,
} from "@goat2/contracts-rs";
import { useClient } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import type { CommandBody } from "../host/wire.ts";
import { defaultSelection, ModelChip } from "../providers/ModelChip.tsx";
import { useProviderEntries } from "../providers/context.tsx";
import { FAINT, INK, MUTED, Toggle, text } from "../providers/ui.tsx";
import {
  confirmDialog,
  hasFavoriteEditorBridge,
  openPathInFavoriteEditor,
} from "@v1/surfaces";
import {
  projectSettingsToast,
  projectTitleNeedsUpdate,
} from "@v1/surfaces/settings";
import { AddProjectCard } from "./projects/AddProjectCard.tsx";
import { ProjectCheckoutsCard } from "./projects/ProjectCheckoutsCard.tsx";
import { ProjectIconBadge, ProjectIconEditorRow } from "./projects/ProjectIconBadge.tsx";
import {
  projectOptionLabel,
  projectRemovalQuestion,
  sortProjectsForPicker,
  toClosedModelSelection,
} from "./projects/projectHelpers.ts";
import { ProjectScriptsCard } from "./projects/ProjectScriptsCard.tsx";
import {
  CARD_STYLE,
  CardHeader,
  DANGER_CARD_STYLE,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PAGE_COLUMN,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SettingRow,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "./projects/styles.tsx";
import { useWebT } from "../i18n/index.ts";

export { projectRemovalQuestion };

function ProjectDetails({
  project,
  allScriptIds,
  onRemoved,
}: {
  readonly project: Project;
  readonly allScriptIds: ReadonlyArray<string>;
  readonly onRemoved: (removedId: string) => void;
}) {
  const webT = useWebT();
  const client = useClient();
  const entries = useProviderEntries();
  const [name, setName] = useState(project.title);
  const [editingFolder, setEditingFolder] = useState(false);
  const [folderDraft, setFolderDraft] = useState(project.workspaceRoot);
  const [folderSuggestions, setFolderSuggestions] = useState<ReadonlyArray<DirectoryBrowseEntry>>([]);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const nameEdited = useRef(false);
  const folderBrowseSeq = useRef(0);
  const lastPickedFolder = useRef<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- keeps editable name input aligned when the host updates the active project title
  useEffect(() => {
    setName(project.title);
  }, [project.id, project.title]);

  // oxlint-disable-next-line goat/react-effect-budget -- fetches host browse_directory suggestions while changing the workspace folder
  useEffect(() => {
    if (!editingFolder) {
      setFolderSuggestions([]);
      return;
    }
    const partialPath = folderDraft.trim();
    if (
      !partialPath ||
      partialPath === lastPickedFolder.current ||
      (!partialPath.startsWith("/") && !partialPath.startsWith("~") && !/^[a-zA-Z]:[\\/]/.test(partialPath))
    ) {
      setFolderSuggestions([]);
      return;
    }
    let active = true;
    const seq = ++folderBrowseSeq.current;
    const timer = window.setTimeout(() => {
      void client
        .command({ type: "browse_directory", partialPath })
        .then((res) => {
          if (!active || folderBrowseSeq.current !== seq) return;
          if (res.ok && res.value?.directoryBrowse) {
            setFolderSuggestions(res.value.directoryBrowse.entries.slice(0, 6));
          } else {
            setFolderSuggestions([]);
          }
        })
        .catch(() => {
          if (active && folderBrowseSeq.current === seq) setFolderSuggestions([]);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [client, editingFolder, folderDraft]);

  const run = async (body: CommandBody, errorTitle: string): Promise<{ readonly ok: boolean; readonly errorMessage?: string }> => {
    setBusy(true);
    try {
      const result = await client.command(body);
      if (!result.ok) {
        const message = result.error?.message ?? "An error occurred.";
        projectSettingsToast("error", errorTitle, message);
        return { ok: false, errorMessage: message };
      }
      return { ok: true };
    } catch (error) {
      const message = error instanceof Error ? error.message : "An error occurred.";
      projectSettingsToast("error", errorTitle, message);
      return { ok: false, errorMessage: message };
    } finally {
      setBusy(false);
    }
  };

  const rename = async () => {
    const title = name.trim();
    const edited = nameEdited.current;
    nameEdited.current = false;
    if (!title) {
      setName(project.title);
      projectSettingsToast("warning", "Project title cannot be empty");
      return;
    }
    if (!projectTitleNeedsUpdate(project.title, project.hasCustomTitle ?? false, title, edited)) return;
    const res = await run({ type: "update_project", projectId: project.id, title }, "Failed to rename project");
    if (!res.ok) setName(project.title);
  };

  const openFolderEdit = () => {
    lastPickedFolder.current = project.workspaceRoot.trim();
    setFolderDraft(project.workspaceRoot);
    setFolderError(null);
    setEditingFolder(true);
  };

  const pickReplacementFolder = async () => {
    const picker = window.goat2Desktop?.pickFolder;
    if (!picker) return;
    setFolderError(null);
    try {
      const picked = await picker({ initialPath: folderDraft.trim() || project.workspaceRoot });
      if (picked) {
        lastPickedFolder.current = picked.trim();
        setFolderDraft(picked);
        setFolderSuggestions([]);
      }
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : "Could not open folder picker.";
      setFolderError(message);
      projectSettingsToast("error", "Failed to pick folder", message);
    }
  };

  const saveFolder = async () => {
    const nextRoot = folderDraft.trim();
    if (!nextRoot) {
      setFolderError("Enter an existing folder path.");
      return;
    }
    if (nextRoot === project.workspaceRoot) {
      setEditingFolder(false);
      setFolderError(null);
      return;
    }
    setFolderError(null);
    const res = await run(
      { type: "update_project", projectId: project.id, workspaceRoot: nextRoot },
      "Failed to update workspace folder",
    );
    if (res.ok) {
      setEditingFolder(false);
    } else if (res.errorMessage) {
      setFolderError(res.errorMessage);
    }
  };

  const saveIcon = async (projectIcon: KnownProjectIcon | null): Promise<boolean> => {
    const res = await run(
      { type: "update_project", projectId: project.id, projectIcon },
      "Failed to update project icon",
    );
    return res.ok;
  };

  const saveScripts = async (scripts: Array<ProjectScript>, errorTitle: string): Promise<boolean> => {
    const res = await run({ type: "update_project", projectId: project.id, scripts }, errorTitle);
    return res.ok;
  };

  const handleRevealInFinder = () => {
    const reveal = window.goat2Desktop?.revealInFinder;
    if (!reveal) return;
    void reveal(project.workspaceRoot).catch((error: unknown) =>
      projectSettingsToast("error", "Failed to open folder", error instanceof Error ? error.message : "An error occurred."),
    );
  };

  const handleOpenInEditor = () => {
    void openPathInFavoriteEditor(project.workspaceRoot, project.workspaceRoot).catch((error: unknown) =>
      projectSettingsToast("error", "Failed to open editor", error instanceof Error ? error.message : "An error occurred."),
    );
  };

  const handleRemove = async () => {
    const confirmed = await confirmDialog(projectRemovalQuestion(project.title), { variant: "destructive" });
    if (!confirmed) return;
    const res = await run(
      { type: "delete_project", projectId: project.id, force: true },
      `Failed to remove "${project.title}"`,
    );
    if (res.ok) onRemoved(project.id);
  };

  const selection = project.defaultModelSelection ?? defaultSelection(entries);
  const envModeValue: "" | ThreadEnvModeKnown =
    project.defaultThreadEnvMode === "local"
      ? "local"
      : project.defaultThreadEnvMode === "worktree"
        ? "worktree"
        : "";
  const isPinned = Boolean(project.pinnedAt);
  const isArchived = Boolean(project.archivedAt);
  const canReveal = Boolean(window.goat2Desktop?.revealInFinder);
  const canOpenEditor = hasFavoriteEditorBridge();
  const canPickFolder = Boolean(window.goat2Desktop?.pickFolder);

  return (
    <section
      aria-label={`${project.title} settings`}
      style={{ display: "flex", flexDirection: "column", gap: 16 }}
    >
      {/* General & Identity */}
      <div data-project-general-card="" style={CARD_STYLE}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 12, minWidth: 0 }}>
            <ProjectIconBadge title={project.title} icon={project.projectIcon} size={36} />
            <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
              <h2 style={{ ...text(15, INK, 600), margin: 0, overflowWrap: "anywhere" }}>{project.title}</h2>
              <span style={text(12, MUTED)}>General project identity and workspace location.</span>
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {isPinned && <StatusPill label="Pinned" tone="info" dot />}
            {isArchived && <StatusPill label="Archived" tone="warn" dot />}
          </div>
        </div>

        <SettingRow
          label="Name"
          description="The shared name for this project in the sidebar and thread lists."
        >
          <input
            aria-label="Project name"
            value={name}
            disabled={busy}
            onChange={(e) => {
              nameEdited.current = true;
              setName(e.target.value);
            }}
            onBlur={() => void rename()}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === "Enter") e.currentTarget.blur();
            }}
            style={{ ...INPUT_STYLE, width: 210 }}
          />
        </SettingRow>

        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <SettingRow
            label="Workspace folder"
            description={project.workspaceRoot}
            monoDescription
          >
            <button
              type="button"
              disabled={busy}
              onClick={() => (editingFolder ? setEditingFolder(false) : openFolderEdit())}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {editingFolder ? "Close" : "Change folder"}
            </button>
            {canReveal && (
              <button
                type="button"
                disabled={busy}
                onClick={handleRevealInFinder}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                Open in Finder
              </button>
            )}
            {canOpenEditor && (
              <button
                type="button"
                disabled={busy}
                onClick={handleOpenInEditor}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                Open in Editor
              </button>
            )}
            {!canReveal && !canOpenEditor && <span style={text(12, FAINT)}>Folder actions in desktop app</span>}
          </SettingRow>

          {editingFolder && (
            <div data-workspace-root-editor="" style={SUBTLE_BOX_STYLE}>
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <input
                  aria-label="Workspace folder path"
                  value={folderDraft}
                  disabled={busy}
                  onChange={(e) => {
                    lastPickedFolder.current = null;
                    setFolderDraft(e.target.value);
                    setFolderError(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                    if (e.key === "Enter") void saveFolder();
                  }}
                  style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: 1, minWidth: 0 }}
                />
                {canPickFolder && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void pickReplacementFolder()}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                  >
                    Browse…
                  </button>
                )}
              </div>
              {folderSuggestions.length > 0 && (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  {folderSuggestions.map((entry) => (
                    <button
                      key={entry.fullPath}
                      type="button"
                      disabled={busy}
                      onClick={() => {
                        lastPickedFolder.current = entry.fullPath.trim();
                        setFolderDraft(entry.fullPath);
                        setFolderSuggestions([]);
                      }}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        padding: "5px 8px",
                        borderRadius: 6,
                        border: "1px solid var(--goat2-border, #ECECEC)",
                        backgroundColor: "var(--goat2-surface, #FFFFFF)",
                        cursor: "pointer",
                        textAlign: "left",
                      }}
                    >
                      <span style={text(12, INK, 500)}>{entry.name}</span>
                      <span style={{ ...text(11, MUTED), ...MONO_TEXT }}>{entry.fullPath}</span>
                    </button>
                  ))}
                </div>
              )}
              {folderError && (
                <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                  {folderError}
                </p>
              )}
              <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setEditingFolder(false);
                    setFolderError(null);
                  }}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void saveFolder()}
                  style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
                >
                  Save folder
                </button>
              </div>
            </div>
          )}
        </div>

        <ProjectIconEditorRow project={project} busy={busy} onSave={saveIcon} />
      </div>

      {/* Workspace & Thread Defaults */}
      <div data-project-defaults-card="" style={CARD_STYLE}>
        <CardHeader
          title="Workspace & thread defaults"
          description="Defaults applied when starting new threads in this project."
        />

        <SettingRow label="Model" description="Default model for new threads in this project." first>
          {selection ? (
            <div style={{ display: "flex", gap: 6, alignItems: "center", flexWrap: "wrap" }}>
              {!project.defaultModelSelection && <span style={text(12, FAINT)}>Automatic</span>}
              <ModelChip
                label="Project"
                variant="field"
                disabled={busy}
                selection={selection}
                onChange={(value) =>
                  void run(
                    {
                      type: "update_project",
                      projectId: project.id,
                      defaultModelSelection: toClosedModelSelection(value),
                    },
                    "Default model not saved",
                  )
                }
              />
              {project.defaultModelSelection && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    void run(
                      { type: "update_project", projectId: project.id, defaultModelSelection: null },
                      "Default model not saved",
                    )
                  }
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  Reset
                </button>
              )}
            </div>
          ) : (
            <span style={text(12, FAINT)}>No providers available</span>
          )}
        </SettingRow>

        <SettingRow
          label="Default workspace mode"
          description="Saved on this project for future thread defaults (new threads still follow the composer workspace selector until draft defaults are wired)."
        >
          <select
            aria-label="Default workspace mode"
            value={envModeValue}
            disabled={busy}
            onChange={(e) => {
              const raw = e.target.value;
              const next: ThreadEnvModeKnown | null = raw === "local" || raw === "worktree" ? raw : null;
              void run(
                { type: "update_project", projectId: project.id, defaultThreadEnvMode: next },
                "Default workspace mode not saved",
              );
            }}
            style={SELECT_STYLE}
          >
            <option value="">Automatic (host default)</option>
            <option value="local">Local checkout</option>
            <option value="worktree">Isolated worktree</option>
          </select>
        </SettingRow>

        <SettingRow
          label="Auto-pull updates"
          description="Saved on this project for future repository sync (automatic background pulling is not yet active on this host)."
        >
          <Toggle
            label="Auto-pull updates"
            on={Boolean(project.autoPull)}
            disabled={busy}
            onChange={(next) =>
              void run(
                { type: "update_project", projectId: project.id, autoPull: next },
                "Auto-pull setting not saved",
              )
            }
          />
        </SettingRow>
      </div>

      {/* Scripts */}
      <ProjectScriptsCard project={project} allScriptIds={allScriptIds} busy={busy} onSaveScripts={saveScripts} />

      {/* Live Checkouts & Worktrees */}
      <ProjectCheckoutsCard project={project} />

      {/* Organization */}
      <div data-project-organization-card="" style={CARD_STYLE}>
        <CardHeader title="Organization" description="Control how this project is organized and archived." />

        <SettingRow
          label="Pin project"
          description="Pins this project to the top of the Projects settings picker and saves the pinned preference on the host."
          first
        >
          <Toggle
            label="Pin project"
            on={isPinned}
            disabled={busy}
            onChange={(next) =>
              void run(
                { type: "update_project", projectId: project.id, pinned: next },
                "Failed to update pin status",
              )
            }
          />
        </SettingRow>

        <SettingRow
          label="Archive"
          description={
            isArchived
              ? "Hidden from project pickers. Threads and files are kept."
              : "Hides the project from project pickers. Threads and files are kept."
          }
        >
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              void run(
                { type: "update_project", projectId: project.id, archived: !isArchived },
                "Failed to update project",
              )
            }
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
          >
            {isArchived ? webT("settings.projects.unarchive") : webT("settings.projects.archive")}
          </button>
        </SettingRow>
      </div>

      {/* Danger Zone */}
      <div data-project-danger-card="" style={DANGER_CARD_STYLE}>
        <CardHeader title={webT("settings.projects.dangerTitle")} />
        <SettingRow
          label={webT("settings.projects.removeTitle")}
          description={webT("settings.projects.removeDescription")}
          first
        >
          <button
            type="button"
            disabled={busy}
            onClick={() => void handleRemove()}
            style={{
              ...SECONDARY_BUTTON,
              color: "var(--goat2-danger-text, #b42318)",
              border: "1px solid var(--goat2-danger-border, #F2C9C9)",
              ...disabledStyle(busy),
            }}
          >
            {webT("settings.projects.removeAction")}
          </button>
        </SettingRow>
      </div>
    </section>
  );
}

export function ProjectsSettingsMain({
  projectId = null,
  onSelect,
}: {
  readonly projectId?: string | null;
  readonly onSelect?: (projectId: string) => void;
} = {}) {
  const webT = useWebT();
  const { projects, unavailable } = useHostProjects();
  const [localSelected, setLocalSelected] = useState<string | null>(projectId);
  const [adding, setAdding] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- keeps uncontrolled fallback selection aligned when a caller changes projectId
  useEffect(() => {
    if (projectId !== null) setLocalSelected(projectId);
  }, [projectId]);

  const sortedProjects = sortProjectsForPicker(projects);
  const allScriptIds = projects.flatMap((item) => item.scripts.map((script) => script.id));
  const selectedId = onSelect ? projectId : localSelected;
  const project = sortedProjects.find((p) => p.id === selectedId) ?? sortedProjects[0];

  const selectProject = (nextId: string) => {
    if (onSelect) onSelect(nextId);
    else setLocalSelected(nextId);
  };

  const handleCreated = (createdId: string) => {
    setAdding(false);
    selectProject(createdId);
  };

  const handleRemoved = (removedId: string) => {
    const remaining = sortedProjects.filter((p) => p.id !== removedId);
    const next = remaining[0];
    if (next) {
      selectProject(next.id);
    } else if (!onSelect) {
      setLocalSelected(null);
    }
  };

  return (
    <div data-settings-page="projects" style={PAGE_SHELL}>
      <div style={PAGE_COLUMN}>
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 16, flexWrap: "wrap" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.projects.title")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>
              {webT("settings.projects.subtitle")}
            </p>
          </div>
          {!unavailable && (
            <button
              type="button"
              onClick={() => setAdding((open) => !open)}
              style={adding ? SECONDARY_BUTTON : PRIMARY_BUTTON}
            >
              {adding ? webT("settings.projects.close") : webT("settings.projects.addProject")}
            </button>
          )}
        </div>

        {adding && !unavailable && (
          <AddProjectCard onCreated={handleCreated} onCancel={() => setAdding(false)} />
        )}

        {unavailable ? (
          <div role="alert" style={CARD_STYLE}>
            <div style={text(13, MUTED)}>{unavailable}</div>
          </div>
        ) : sortedProjects.length === 0 ? (
          <div style={CARD_STYLE}>
            <div style={text(14, INK, 500)}>{webT("settings.projects.emptyTitle")}</div>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {webT("settings.projects.emptyDescription")}
            </p>
            {!adding && (
              <div>
                <button type="button" onClick={() => setAdding(true)} style={PRIMARY_BUTTON}>
                  {webT("settings.projects.addProject")}
                </button>
              </div>
            )}
          </div>
        ) : (
          <>
            <div
              style={{
                ...CARD_STYLE,
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                flexWrap: "wrap",
                padding: "12px 16px",
              }}
            >
              <label style={{ display: "flex", alignItems: "center", gap: 10, flex: "1 1 280px", minWidth: 0 }}>
                <span style={text(13, INK, 500)}>{webT("settings.projects.projectLabel")}</span>
                <select
                  aria-label={webT("settings.projects.projectLabel")}
                  value={project?.id ?? ""}
                  onChange={(e) => selectProject(e.target.value)}
                  style={{ ...SELECT_STYLE, flex: "1 1 200px", maxWidth: 480, padding: "6px 10px", ...text(13, INK) }}
                >
                  {sortedProjects.map((item) => (
                    <option key={item.id} value={item.id}>
                      {projectOptionLabel(item)}
                    </option>
                  ))}
                </select>
              </label>
              <span style={text(12, FAINT)}>
                {sortedProjects.length === 1
                  ? webT("settings.projects.countOne", { count: sortedProjects.length })
                  : webT("settings.projects.countOther", { count: sortedProjects.length })}
              </span>
            </div>

            {project && (
              <ProjectDetails
                key={project.id}
                project={project}
                allScriptIds={allScriptIds}
                onRemoved={handleRemoved}
              />
            )}
          </>
        )}
      </div>
    </div>
  );
}
