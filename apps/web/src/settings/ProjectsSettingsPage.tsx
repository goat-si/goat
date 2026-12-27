import { localizeHostError } from "../i18n/hostErrors";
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
  projectSettingsToast,
  projectTitleNeedsUpdate,
} from "../surfaces.ts";
import { ProjectServersCard } from "../project-servers/ProjectServersCard.tsx";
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
import { ProjectTaskFolderSecretsCard } from "./projects/ProjectTaskFolderSecretsCard.tsx";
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

async function runProjectCommand(
  client: ReturnType<typeof useClient>,
  body: CommandBody,
  errorTitle: string,
  webT: ReturnType<typeof useWebT>,
  setBusy: (busy: boolean) => void,
): Promise<{ readonly ok: boolean; readonly errorMessage?: string }> {
  setBusy(true);
  try {
    const result = await client.command(body);
    if (!result.ok) {
      const message = (result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("settings.projects.errorGeneric");
      projectSettingsToast("error", errorTitle, message);
      return { ok: false, errorMessage: message };
    }
    return { ok: true };
  } catch (error) {
    const message = error instanceof Error ? error.message : webT("settings.projects.errorGeneric");
    projectSettingsToast("error", errorTitle, message);
    return { ok: false, errorMessage: message };
  } finally {
    setBusy(false);
  }
}

export function ProjectDetails({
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
  const [mainMissing, setMainMissing] = useState(false);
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

  const run = (body: CommandBody, errorTitle: string) =>
    runProjectCommand(client, body, errorTitle, webT, setBusy);

  const rename = async () => {
    const title = name.trim();
    const edited = nameEdited.current;
    nameEdited.current = false;
    if (!title) {
      setName(project.title);
      projectSettingsToast("warning", webT("settings.projects.titleEmptyWarning"));
      return;
    }
    if (!projectTitleNeedsUpdate(project.title, project.hasCustomTitle ?? false, title, edited)) return;
    const res = await run({ type: "update_project", projectId: project.id, title }, webT("settings.projects.renameFailed"));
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
      const message = error instanceof Error ? error.message : webT("settings.projects.pickFolderError");
      setFolderError(message);
      projectSettingsToast("error", webT("settings.projects.pickFolderFailed"), message);
    }
  };

  const saveFolder = async () => {
    const nextRoot = folderDraft.trim();
    if (!nextRoot) {
      setFolderError(webT("settings.projects.folderRequired"));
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
      webT("settings.projects.updateFolderFailed"),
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
      webT("settings.projects.updateIconFailed"),
    );
    return res.ok;
  };

  const saveScripts = async (scripts: Array<ProjectScript>, errorTitle: string): Promise<boolean> => {
    const res = await run({ type: "update_project", projectId: project.id, scripts }, errorTitle);
    return res.ok;
  };

  const saveRepositoryActions = async (enabled: boolean): Promise<void> => {
    const body = { type: "update_project" as const, projectId: project.id, repositoryActionsEnabled: enabled };
    await run(body, webT("settings.projects.scripts.repositoryActionsUpdateFailed"));
  };

  const handleRevealInFinder = () => {
    const reveal = window.goat2Desktop?.revealInFinder;
    if (!reveal) return;
    void reveal(project.workspaceRoot).catch((error: unknown) =>
      projectSettingsToast("error", webT("settings.projects.openFolderFailed"), error instanceof Error ? error.message : webT("settings.projects.errorGeneric")),
    );
  };

  const handleOpenInEditor = () => {
    void openPathInFavoriteEditor(project.workspaceRoot, project.workspaceRoot).catch((error: unknown) =>
      projectSettingsToast("error", webT("settings.projects.openEditorFailed"), error instanceof Error ? error.message : webT("settings.projects.errorGeneric")),
    );
  };

  const handleRemove = async () => {
    const confirmed = await confirmDialog(projectRemovalQuestion(project.title), { variant: "destructive" });
    if (!confirmed) return;
    const res = await run(
      { type: "delete_project", projectId: project.id, force: true },
      webT("settings.projects.removeFailed", { title: project.title }),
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
  // #5710: the button names the file manager the desktop opens (Electron's shell.showItemInFolder).
  const revealLabel =
    window.goat2Desktop?.platform === "win32"
      ? webT("settings.projects.openInFileExplorer")
      : window.goat2Desktop?.platform === "darwin"
        ? webT("settings.projects.openInFinder")
        : webT("settings.projects.openInFileManager");
  const canOpenEditor = hasFavoriteEditorBridge();
  const canPickFolder = Boolean(window.goat2Desktop?.pickFolder);

  return (
    <section
      aria-label={webT("settings.projects.sectionAria", { title: project.title })}
      style={{ display: "flex", flexDirection: "column", gap: 16 }}
    >
      {/* General & Identity */}
      <div data-project-general-card="" style={CARD_STYLE}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 12, minWidth: 0 }}>
            <ProjectIconBadge title={project.title} icon={project.projectIcon} size={36} />
            <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
              <h2 style={{ ...text(15, INK, 600), margin: 0, overflowWrap: "anywhere" }}>{project.title}</h2>
              <span style={text(12, MUTED)}>{webT("settings.projects.generalDescription")}</span>
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {isPinned && <StatusPill label={webT("settings.projects.pinned")} tone="info" dot />}
            {isArchived && <StatusPill label={webT("settings.projects.archived")} tone="warn" dot />}
          </div>
        </div>

        <SettingRow
          label={webT("settings.projects.nameLabel")}
          description={webT("settings.projects.nameDescription")}
        >
          <input
            aria-label={webT("settings.projects.nameAria")}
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
            label={webT("settings.projects.folderLabel")}
            description={project.workspaceRoot}
            monoDescription
          >
            <button
              type="button"
              disabled={busy}
              onClick={() => (editingFolder ? setEditingFolder(false) : openFolderEdit())}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {editingFolder ? webT("settings.projects.close") : webT("settings.projects.changeFolder")}
            </button>
            {canReveal && (
              <button
                type="button"
                disabled={busy}
                onClick={handleRevealInFinder}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {revealLabel}
              </button>
            )}
            {canOpenEditor && (
              <button
                type="button"
                disabled={busy}
                onClick={handleOpenInEditor}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {webT("settings.projects.openInEditor")}
              </button>
            )}
            {!canReveal && !canOpenEditor && <span style={text(12, FAINT)}>{webT("settings.projects.folderActionsDesktop")}</span>}
          </SettingRow>

          {mainMissing && (
            <div
              role="status"
              data-project-folder-missing=""
              style={{ ...SUBTLE_BOX_STYLE, flexDirection: "row", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap" }}
            >
              <p style={{ ...text(12, INK), flex: "1 1 260px", margin: 0, minWidth: 0 }}>{webT("settings.projects.folderMissing")}</p>
              <div style={{ display: "flex", gap: 8, flexShrink: 0 }}>
                {/* Hidden while the editor is open: opening it again would drop the typed path. */}
                {!editingFolder && (
                  <button type="button" disabled={busy} onClick={openFolderEdit} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>
                    {webT("settings.projects.changeFolder")}
                  </button>
                )}
                <button type="button" disabled={busy} onClick={() => void handleRemove()} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>
                  {webT("settings.projects.removeAction")}
                </button>
              </div>
            </div>
          )}

          {editingFolder && (
            <div data-workspace-root-editor="" style={SUBTLE_BOX_STYLE}>
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <input
                  aria-label={webT("settings.projects.folderPathAria")}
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
                    {webT("settings.projects.add.browse")}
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
                        borderRadius: "var(--radius-mark)",
                        border: "1px solid var(--goat2-border, #ECECEC)",
                        backgroundColor: "var(--goat2-surface, #FFFFFF)",
                        cursor: "pointer",
                        textAlign: "left",
                      }}
                    >
                      <span style={text(12, INK, 500)}>{entry.name}</span>
                      <span style={{ ...text(12, MUTED), ...MONO_TEXT }}>{entry.fullPath}</span>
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
                  {webT("settings.projects.add.cancel")}
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void saveFolder()}
                  style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {webT("settings.projects.saveFolder")}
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
          title={webT("settings.projects.defaultsTitle")}
          description={webT("settings.projects.defaultsDescription")}
        />

        <SettingRow label={webT("settings.projects.modelLabel")} description={webT("settings.projects.modelDescription")} first>
          {selection || entries?.some((entry) => entry.enabled) ? (
            <div style={{ display: "flex", gap: 6, alignItems: "center", flexWrap: "wrap" }}>
              <ModelChip
                label={webT("settings.projects.projectLabel")}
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
                    webT("settings.projects.modelNotSaved"),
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
                      webT("settings.projects.modelNotSaved"),
                    )
                  }
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {webT("settings.projects.reset")}
                </button>
              )}
            </div>
          ) : (
            <span style={text(12, FAINT)}>{webT("settings.projects.noProviders")}</span>
          )}
        </SettingRow>

        <SettingRow
          label={webT("settings.projects.envModeLabel")}
          description={webT("settings.projects.envModeDescription")}
        >
          <select
            className="goat2-select"
            aria-label={webT("settings.projects.envModeLabel")}
            value={envModeValue}
            disabled={busy}
            onChange={(e) => {
              const raw = e.target.value;
              const next: ThreadEnvModeKnown | null = raw === "local" || raw === "worktree" ? raw : null;
              void run(
                { type: "update_project", projectId: project.id, defaultThreadEnvMode: next },
                webT("settings.projects.envModeNotSaved"),
              );
            }}
            style={SELECT_STYLE}
          >
            <option value="">{webT("settings.projects.envAutomatic")}</option>
            <option value="local">{webT("settings.projects.envLocal")}</option>
            <option value="worktree">{webT("settings.projects.envWorktree")}</option>
          </select>
        </SettingRow>

        <SettingRow
          label={webT("settings.projects.autoPullLabel")}
          description={webT("settings.projects.autoPullDescription")}
        >
          <Toggle
            label={webT("settings.projects.autoPullLabel")}
            on={Boolean(project.autoPull)}
            disabled={busy}
            onChange={(next) =>
              void run(
                { type: "update_project", projectId: project.id, autoPull: next },
                webT("settings.projects.autoPullNotSaved"),
              )
            }
          />
        </SettingRow>
      </div>

      <ProjectServersCard projectId={project.id} />

      {/* Scripts */}
      <ProjectScriptsCard project={project} allScriptIds={allScriptIds} busy={busy} onSaveScripts={saveScripts} onSaveRepositoryActions={saveRepositoryActions} />

      {/* Task Folder & Secrets (P15-PR5) */}
      <ProjectTaskFolderSecretsCard
        project={project}
        disabled={busy}
        onSaveMembers={async (memberRoots) => {
          const res = await run(
            {
              type: "update_project",
              projectId: project.id,
              memberRoots: [...memberRoots],
            },
            webT("settings.projects.secrets.checkFailed"),
          );
          if (!res.ok) throw new Error(res.errorMessage ?? webT("settings.projects.secrets.checkFailed"));
        }}
      />

      {/* Live Checkouts & Worktrees */}
      <ProjectCheckoutsCard project={project} onMainMissingChange={setMainMissing} />

      {/* Organization */}
      <div data-project-organization-card="" style={CARD_STYLE}>
        <CardHeader title={webT("settings.projects.organizationTitle")} description={webT("settings.projects.organizationDescription")} />

        <SettingRow
          label={webT("settings.projects.pinLabel")}
          description={webT("settings.projects.pinDescription")}
          first
        >
          <Toggle
            label={webT("settings.projects.pinLabel")}
            on={isPinned}
            disabled={busy}
            onChange={(next) =>
              void run(
                { type: "update_project", projectId: project.id, pinned: next },
                webT("settings.projects.pinFailed"),
              )
            }
          />
        </SettingRow>

        <SettingRow
          label={webT("settings.projects.archive")}
          description={
            isArchived
              ? webT("settings.projects.archivedDescription")
              : webT("settings.projects.archiveDescription")
          }
        >
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              void run(
                { type: "update_project", projectId: project.id, archived: !isArchived },
                webT("settings.projects.updateFailed"),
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
                  className="goat2-select"
                  aria-label={webT("settings.projects.projectLabel")}
                  value={project?.id ?? ""}
                  onChange={(e) => selectProject(e.target.value)}
                  style={{ ...SELECT_STYLE, flex: "1 1 200px", maxWidth: 480, padding: "6px 28px 6px 10px", ...text(13, INK, 500) }}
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
