import { useEffect, useRef, useState } from "react";
import type { DirectoryBrowseEntry } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { projectSettingsToast } from "@v1/surfaces";
import { buildCreateProjectCommand, inferProjectTitleFromPath } from "./projectHelpers.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  SUBTLE_BOX_STYLE,
} from "./styles.tsx";

export function AddProjectCard({
  onCreated,
  onCancel,
}: {
  readonly onCreated: (projectId: string) => void;
  readonly onCancel: () => void;
}) {
  const client = useClient();
  const [mode, setMode] = useState<"folder" | "title">("folder");
  const [workspaceRoot, setWorkspaceRoot] = useState("");
  const [title, setTitle] = useState("");
  const [createIfMissing, setCreateIfMissing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [suggestions, setSuggestions] = useState<ReadonlyArray<DirectoryBrowseEntry>>([]);
  const browseSeq = useRef(0);
  const lastPickedPath = useRef<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- queries host browse_directory suggestions as the user types a folder path
  useEffect(() => {
    if (mode !== "folder") {
      setSuggestions([]);
      return;
    }
    const partialPath = workspaceRoot.trim();
    if (
      !partialPath ||
      partialPath === lastPickedPath.current ||
      (!partialPath.startsWith("/") && !partialPath.startsWith("~") && !/^[a-zA-Z]:[\\/]/.test(partialPath))
    ) {
      setSuggestions([]);
      return;
    }
    let active = true;
    const seq = ++browseSeq.current;
    const timer = window.setTimeout(() => {
      void client
        .command({ type: "browse_directory", partialPath })
        .then((res) => {
          if (!active || browseSeq.current !== seq) return;
          if (res.ok && res.value?.directoryBrowse) {
            setSuggestions(res.value.directoryBrowse.entries.slice(0, 6));
          } else {
            setSuggestions([]);
          }
        })
        .catch(() => {
          if (active && browseSeq.current === seq) setSuggestions([]);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [client, mode, workspaceRoot]);

  const pickFolder = async () => {
    const picker = window.goat2Desktop?.pickFolder;
    if (!picker) return;
    setError(null);
    try {
      const picked = await picker(workspaceRoot.trim() ? { initialPath: workspaceRoot.trim() } : undefined);
      if (picked) {
        lastPickedPath.current = picked.trim();
        setWorkspaceRoot(picked);
        setSuggestions([]);
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : "Could not open folder picker.";
      setError(msg);
      projectSettingsToast("error", "Failed to pick folder", msg);
    }
  };

  const submit = async () => {
    const built = buildCreateProjectCommand({
      mode,
      workspaceRoot,
      title,
      createWorkspaceRootIfMissing: createIfMissing,
    });
    if (!built.ok) {
      setError(built.error);
      return;
    }
    setError(null);
    setBusy(true);
    try {
      const result = await client.command(built.command);
      if (!result.ok) {
        const message = result.error?.message ?? "Could not add project.";
        setError(message);
        projectSettingsToast("error", "Failed to add project", message);
        return;
      }
      const created = result.value?.projectCreated ?? result.value?.projectOpened?.project;
      const commitError = result.value?.projectCreated?.commitError;
      if (commitError) {
        projectSettingsToast("warning", "Project created without initial commit", commitError);
      }
      if (created) {
        onCreated(created.id);
      } else {
        onCancel();
      }
    } catch (err: unknown) {
      const message = err instanceof Error ? err.message : "Could not add project.";
      setError(message);
      projectSettingsToast("error", "Failed to add project", message);
    } finally {
      setBusy(false);
    }
  };

  const inferredTitle = inferProjectTitleFromPath(workspaceRoot);
  const canPickFolder = Boolean(window.goat2Desktop?.pickFolder);

  return (
    <section aria-label="Add project" data-add-project-card="" style={CARD_STYLE}>
      <CardHeader
        title="Add project"
        description="Connect a local folder or scaffold a fresh git-initialized project on this host."
      />

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div style={SEGMENT_TRACK} role="group" aria-label="Add project mode">
          <button
            type="button"
            aria-pressed={mode === "folder"}
            disabled={busy}
            onClick={() => {
              setMode("folder");
              setError(null);
            }}
            style={segmentButtonStyle(mode === "folder")}
          >
            From folder
          </button>
          <button
            type="button"
            aria-pressed={mode === "title"}
            disabled={busy}
            onClick={() => {
              setMode("title");
              setError(null);
            }}
            style={segmentButtonStyle(mode === "title")}
          >
            New from title
          </button>
        </div>
      </div>

      {mode === "folder" ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-folder-input" style={text(12, INK, 500)}>
              Workspace folder
            </label>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <input
                id="add-project-folder-input"
                aria-label="Folder path"
                value={workspaceRoot}
                disabled={busy}
                placeholder="/path/to/repository or ~/Projects/app"
                onChange={(e) => {
                  lastPickedPath.current = null;
                  setWorkspaceRoot(e.target.value);
                  setError(null);
                }}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter") void submit();
                }}
                style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: 1, minWidth: 0 }}
              />
              {canPickFolder && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void pickFolder()}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  Browse…
                </button>
              )}
            </div>
          </div>

          {suggestions.length > 0 && (
            <div style={SUBTLE_BOX_STYLE} role="listbox" aria-label="Folder suggestions">
              <span style={text(11, FAINT, 500)}>Matching folders</span>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                {suggestions.map((entry) => (
                  <button
                    key={entry.fullPath}
                    type="button"
                    role="option"
                    aria-selected={false}
                    disabled={busy}
                    onClick={() => {
                      lastPickedPath.current = entry.fullPath.trim();
                      setWorkspaceRoot(entry.fullPath);
                      setSuggestions([]);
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
            </div>
          )}

          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-name-input" style={text(12, INK, 500)}>
              Project name (optional)
            </label>
            <input
              id="add-project-name-input"
              aria-label="New project name"
              value={title}
              disabled={busy}
              placeholder={inferredTitle || "Derived from folder name"}
              onChange={(e) => {
                setTitle(e.target.value);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, maxWidth: 320 }}
            />
          </div>

          <label style={{ display: "inline-flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
            <input
              type="checkbox"
              checked={createIfMissing}
              disabled={busy}
              onChange={(e) => setCreateIfMissing(e.target.checked)}
            />
            <span style={text(12, INK)}>Create folder on disk if it does not exist yet</span>
          </label>
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-title-only-input" style={text(12, INK, 500)}>
              Project title
            </label>
            <input
              id="add-project-title-only-input"
              aria-label="New project title"
              value={title}
              disabled={busy}
              placeholder="My New Project"
              onChange={(e) => {
                setTitle(e.target.value);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, maxWidth: 320 }}
            />
          </div>
          <p style={{ ...text(12, MUTED), margin: 0 }}>
            Creates a new git-initialized folder inside this host&apos;s projects directory. You can configure scripts and
            defaults right after it is created.
          </p>
        </div>
      )}

      {error && (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          {error}
        </p>
      )}

      <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
        <button
          type="button"
          disabled={busy}
          onClick={onCancel}
          style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
        >
          Cancel
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => void submit()}
          style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
        >
          {busy ? "Adding…" : mode === "title" ? "Create project" : "Add project"}
        </button>
      </div>
    </section>
  );
}
