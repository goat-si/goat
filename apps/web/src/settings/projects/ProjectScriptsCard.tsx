import { CardPreview } from "../../CardPreview.tsx";
import { useState } from "react";
import type { Project, ProjectScript, ProjectScriptIcon } from "@goat2/contracts-rs";
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { confirmDialog } from "../../surfaces.ts";
import { KeptTextChanged } from "../../ui-state/KeptTextChanged.tsx";
import { keptPlace, useKeptText } from "../../ui-state/keptText.ts";
import {
  draftFromProjectScript,
  emptyScriptDraft,
  findRoleOwner,
  PROJECT_SCRIPT_ICONS,
  scriptBadgeLabels,
  upsertProjectScript,
  validateScriptDraft,
  type ScriptDraft,
} from "./projectHelpers.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "./styles.tsx";

function ScriptTypeGlyph({ icon }: { readonly icon: ProjectScriptIcon }) {
  const common = {
    width: 14,
    height: 14,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: MUTED,
    strokeWidth: 1.9,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (icon) {
    case "test":
      return <svg {...common}><path d="M9 3h6M10 3v6l-5 9a2 2 0 0 0 1.7 3h10.6A2 2 0 0 0 19 18l-5-9V3" /></svg>;
    case "lint":
      return <svg {...common}><path d="M20 6 9 17l-5-5" /></svg>;
    case "configure":
      return <svg {...common}><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4l-5.6 5.6a1.5 1.5 0 0 0 2.1 2.1l5.6-5.6a4 4 0 0 0 5.4-5.4l-2.2 2.2-2.1-2.1 2.2-2.2Z" /></svg>;
    case "build":
      return <svg {...common}><path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" /><path d="m3.3 7 8.7 5 8.7-5M12 22V12" /></svg>;
    case "debug":
      return <svg {...common}><circle cx="12" cy="13" r="5" /><path d="M12 8V4M4 13h3M17 13h3M6 7l2.5 2.5M18 7l-2.5 2.5" /></svg>;
    case "play":
    default:
      return <svg {...common}><polygon points="6 4 20 12 6 20 6 4" /></svg>;
  }
}

const NEW_SCRIPT = "";
type KeptScripts = Readonly<Record<string, { readonly draft: ScriptDraft; readonly base: string }>>;

export function ProjectScriptsCard({
  project,
  allScriptIds,
  busy,
  onSaveScripts,
  onSaveRepositoryActions,
}: {
  readonly project: Project;
  readonly allScriptIds: ReadonlyArray<string>;
  readonly busy: boolean;
  readonly onSaveScripts: (scripts: Array<ProjectScript>, errorTitle: string) => Promise<boolean>;
  readonly onSaveRepositoryActions: (enabled: boolean) => Promise<void>;
}) {
  const webT = useWebT();
  // What was entered per script ("" is the new one), and what the script was then. The editor opens on it again.
  const [kept, keep] = useKeptText<KeptScripts>(keptPlace("project-scripts", project.id));
  const [target, setTarget] = useState<string | null>(() => Object.keys(kept ?? {}).at(-1) ?? null);
  const [validationError, setValidationError] = useState<string | null>(null);

  const editorMode = target === null ? "closed" : "open";
  const edited = target === null || target === NEW_SCRIPT ? undefined : project.scripts.find((script) => script.id === target);
  // A script that was removed meanwhile cannot be changed any more: what was written for it is added as a new one.
  const editingId = edited?.id ?? null;
  const removed = target !== null && target !== NEW_SCRIPT && edited === undefined;
  const start = edited ? draftFromProjectScript(edited) : emptyScriptDraft();
  const base = JSON.stringify(start);
  const keptScript = target === null ? undefined : kept?.[target];
  const draft = keptScript?.draft ?? start;
  const newer = !busy && edited !== undefined && keptScript !== undefined && keptScript.base !== base;
  const setDraft = (change: (current: ScriptDraft) => ScriptDraft) => {
    if (target === null) return;
    keep((all) => ({ ...all, [target]: { draft: change(all?.[target]?.draft ?? start), base: all?.[target]?.base ?? base } }));
  };
  const forget = (id: string) => keep((all) => {
    const rest = Object.entries(all ?? {}).filter(([key]) => key !== id);
    return rest.length > 0 ? Object.fromEntries(rest) : undefined;
  });

  const openEditor = (id: string) => {
    setValidationError(null);
    setTarget(id);
  };

  const closeEditor = () => {
    if (target !== null) forget(target);
    setTarget(null);
    setValidationError(null);
  };

  const saveDraft = async () => {
    const error = validateScriptDraft(draft);
    if (error) {
      setValidationError(error);
      return;
    }
    setValidationError(null);
    const { nextScripts, saved: script } = upsertProjectScript(project.scripts, draft, editingId, allScriptIds);
    const saved = await onSaveScripts(
      nextScripts,
      editingId ? webT("settings.projects.scripts.updateFailed") : webT("settings.projects.scripts.addFailed"),
    );
    if (!saved || target === null) return;
    // What was written since then stays, and goes on from the script as it is saved now.
    keep((all) => {
      const current = all?.[target];
      if (current === undefined || JSON.stringify(current.draft) !== JSON.stringify(draft)) return current && { ...all, [target]: { ...current, base: JSON.stringify(draftFromProjectScript(script)) } };
      const rest = Object.entries(all ?? {}).filter(([key]) => key !== target);
      return rest.length > 0 ? Object.fromEntries(rest) : undefined;
    });
    setTarget(null);
    setValidationError(null);
  };

  const removeScript = async (script: ProjectScript) => {
    const confirmed = await confirmDialog(
      webT("settings.projects.scripts.removeConfirm", { name: script.name, project: project.title }),
      { variant: "destructive" },
    );
    if (!confirmed) return;
    const nextScripts = project.scripts.filter((item) => item.id !== script.id);
    const saved = await onSaveScripts(nextScripts, webT("settings.projects.scripts.removeFailed", { name: script.name }));
    if (!saved) return;
    forget(script.id);
    if (editingId === script.id) setTarget(null);
  };

  const setupOwner = draft.runOnWorktreeCreate
    ? findRoleOwner(project.scripts, "runOnWorktreeCreate", editingId)
    : null;
  const settleOwner = draft.runOnSettle
    ? findRoleOwner(project.scripts, "runOnSettle", editingId)
    : null;
  const checkOwner = draft.runAsCheck
    ? findRoleOwner(project.scripts, "runAsCheck", editingId)
    : null;

  return (
    <div data-project-scripts-card="" style={CARD_STYLE}>
      <CardHeader
        title={webT("settings.projects.scripts.title")}
        description={webT("settings.projects.scripts.description")}
        action={
          editorMode === "closed" ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => openEditor(NEW_SCRIPT)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.projects.scripts.add")}
            </button>
          ) : null
        }
      />

      <label style={{ ...text(12, INK), display: "flex", alignItems: "center", gap: 8, marginBottom: 12 }}>
        <input
          type="checkbox"
          aria-label={webT("settings.projects.scripts.disableRepositoryActions")}
          checked={project.repositoryActionsEnabled === false}
          disabled={busy}
          onChange={(event) => { void onSaveRepositoryActions(!event.currentTarget.checked); }}
        />
        {webT("settings.projects.scripts.disableRepositoryActions")}
      </label>

      {project.scripts.length === 0 && editorMode === "closed" ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {webT("settings.projects.scripts.empty")}
        </p>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {project.scripts.map((script) => {
            const badges = scriptBadgeLabels(script);
            return (
              <div
                key={script.id}
                data-project-script-row={script.id}
                style={{
                  ...SUBTLE_BOX_STYLE,
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
                  <div style={{ display: "flex", alignItems: "flex-start", gap: 8, minWidth: 0, flex: 1 }}>
                    <span style={{ paddingTop: 2, display: "inline-flex", flexShrink: 0 }}>
                      <ScriptTypeGlyph icon={script.icon} />
                    </span>
                    <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
                      <div style={text(13, INK, 500)}>{script.name}</div>
                      <code style={{ ...text(12, MUTED), ...MONO_TEXT }}><CardPreview text={script.command} /></code>
                      {script.previewUrl && (
                        <span style={{ ...text(12, MUTED), ...MONO_TEXT }}><CardPreview text={webT("settings.projects.scripts.previewLine", { url: script.previewUrl })} /></span>
                      )}
                    </div>
                  </div>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    <button
                      type="button"
                      aria-label={webT("settings.projects.scripts.editAria", { name: script.name })}
                      disabled={busy}
                      onClick={() => openEditor(script.id)}
                      style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                    >
                      {webT("settings.projects.scripts.edit")}
                    </button>
                    <button
                      type="button"
                      aria-label={webT("settings.projects.scripts.removeAria", { name: script.name })}
                      disabled={busy}
                      onClick={() => void removeScript(script)}
                      style={{
                        ...SECONDARY_BUTTON,
                        color: "var(--goat2-danger, #D83A3A)",
                        border: "1px solid var(--goat2-danger-border, #F2C9C9)",
                        ...disabledStyle(busy),
                      }}
                    >
                      {webT("settings.projects.scripts.remove")}
                    </button>
                  </div>
                </div>
                {badges.length > 0 && (
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 6, paddingLeft: 22 }}>
                    {badges.map((badge) => (
                      <StatusPill key={badge} label={badge} tone="info" />
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {editorMode !== "closed" && (
        <div
          data-script-editor=""
          style={{
            ...SUBTLE_BOX_STYLE,
            gap: 10,
            padding: "12px 14px",
          }}
        >
          <div style={text(13, INK, 600)}>{editingId ? webT("settings.projects.scripts.editTitle") : webT("settings.projects.scripts.newTitle")}</div>

          <div style={{ display: "flex", gap: 10, flexWrap: "wrap" }}>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, flex: "1 1 200px" }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.scripts.nameLabel")}</span>
              <input
                aria-label={webT("settings.projects.scripts.nameAria")}
                value={draft.name}
                disabled={busy}
                placeholder={webT("settings.projects.scripts.namePlaceholder")}
                onChange={(e) => {
                  setDraft((prev) => ({ ...prev, name: e.target.value }));
                  setValidationError(null);
                }}
                style={INPUT_STYLE}
              />
            </label>
            <label style={{ display: "flex", flexDirection: "column", gap: 4, width: 150 }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.scripts.iconLabel")}</span>
              <select
                aria-label={webT("settings.projects.scripts.iconAria")}
                value={draft.icon}
                disabled={busy}
                onChange={(e) => setDraft((prev) => ({ ...prev, icon: e.target.value as ProjectScriptIcon }))}
                style={{ ...SELECT_STYLE, height: 32 }}
              >
                {PROJECT_SCRIPT_ICONS.map((item) => (
                  <option key={item.value} value={item.value}>
                    {item.label}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, INK, 500)}>{webT("settings.projects.scripts.commandLabel")}</span>
            <textarea
              aria-label={webT("settings.projects.scripts.commandAria")}
              rows={2}
              value={draft.command}
              disabled={busy}
              placeholder="pnpm install && pnpm test"
              onChange={(e) => {
                setDraft((prev) => ({ ...prev, command: e.target.value }));
                setValidationError(null);
              }}
              style={{ ...INPUT_STYLE, ...MONO_TEXT, resize: "vertical" }}
            />
          </label>

          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={text(12, INK, 500)}>{webT("settings.projects.scripts.triggers")}</span>

            <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
              <input
                type="checkbox"
                checked={draft.runOnWorktreeCreate}
                disabled={busy}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    runOnWorktreeCreate: e.target.checked,
                    waitForSetup: e.target.checked ? prev.waitForSetup : false,
                  }))
                }
              />
              <span style={text(12, INK)}>{webT("settings.projects.scripts.runOnWorktreeCreate")}</span>
            </label>

            {draft.runOnWorktreeCreate && (
              <div style={{ paddingLeft: 22, display: "flex", flexDirection: "column", gap: 4 }}>
                <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
                  <input
                    type="checkbox"
                    checked={draft.waitForSetup}
                    disabled={busy}
                    onChange={(e) => setDraft((prev) => ({ ...prev, waitForSetup: e.target.checked }))}
                  />
                  <span style={text(12, MUTED)}>{webT("settings.projects.scripts.waitForSetup")}</span>
                </label>
                {setupOwner && (
                  <span style={text(12, "var(--goat2-status-warn, #C27A0E)")}>
                    {webT("settings.projects.scripts.setupOwnerMove", { name: setupOwner.name })}
                  </span>
                )}
              </div>
            )}

            <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
              <input
                type="checkbox"
                checked={draft.runOnSettle}
                disabled={busy}
                onChange={(e) => setDraft((prev) => ({ ...prev, runOnSettle: e.target.checked }))}
              />
              <span style={text(12, INK)}>{webT("settings.projects.scripts.runOnSettle")}</span>
            </label>
            {settleOwner && (
              <span style={{ ...text(12, "var(--goat2-status-warn, #C27A0E)"), paddingLeft: 22 }}>
                {webT("settings.projects.scripts.settleOwnerMove", { name: settleOwner.name })}
              </span>
            )}

            <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
              <input
                type="checkbox"
                checked={draft.stopOnSettle}
                disabled={busy}
                onChange={(e) => setDraft((prev) => ({ ...prev, stopOnSettle: e.target.checked }))}
              />
              <span style={text(12, INK)}>{webT("settings.projects.scripts.stopOnSettle")}</span>
            </label>

            <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
              <input
                type="checkbox"
                checked={draft.runAsCheck}
                disabled={busy}
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    runAsCheck: e.target.checked,
                    checkInSharedCheckout: e.target.checked ? prev.checkInSharedCheckout : false,
                  }))
                }
              />
              <span style={text(12, INK)}>{webT("settings.projects.scripts.runAsCheck")}</span>
            </label>

            {draft.runAsCheck && (
              <div style={{ paddingLeft: 22, display: "flex", flexDirection: "column", gap: 4 }}>
                <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
                  <input
                    type="checkbox"
                    checked={draft.checkInSharedCheckout}
                    disabled={busy}
                    onChange={(e) => setDraft((prev) => ({ ...prev, checkInSharedCheckout: e.target.checked }))}
                  />
                  <span style={text(12, MUTED)}>{webT("settings.projects.scripts.checkInShared")}</span>
                </label>
                {checkOwner && (
                  <span style={text(12, "var(--goat2-status-warn, #C27A0E)")}>
                    {webT("settings.projects.scripts.checkOwnerMove", { name: checkOwner.name })}
                  </span>
                )}
              </div>
            )}
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={text(12, INK, 500)}>{webT("settings.projects.scripts.previewLabel")}</span>
              <input
                aria-label={webT("settings.projects.scripts.previewAria")}
                value={draft.previewUrl}
                disabled={busy}
                placeholder="http://localhost:3000"
                onChange={(e) =>
                  setDraft((prev) => ({
                    ...prev,
                    previewUrl: e.target.value,
                    autoOpenPreview: e.target.value.trim() ? prev.autoOpenPreview : false,
                  }))
                }
                style={{ ...INPUT_STYLE, ...MONO_TEXT }}
              />
            </label>
            {draft.previewUrl.trim().length > 0 && (
              <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
                <input
                  type="checkbox"
                  checked={draft.autoOpenPreview}
                  disabled={busy}
                  onChange={(e) => setDraft((prev) => ({ ...prev, autoOpenPreview: e.target.checked }))}
                />
                <span style={text(12, MUTED)}>{webT("settings.projects.scripts.autoOpenPreview")}</span>
              </label>
            )}
          </div>

          {validationError && (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {validationError}
            </p>
          )}

          {removed ? <p role="status" style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.projects.scripts.removedMeanwhile")}</p> : null}
          {newer ? <KeptTextChanged onUseNew={() => { if (target !== null) forget(target); }} /> : null}
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <button
              type="button"
              disabled={busy}
              onClick={closeEditor}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.projects.add.cancel")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void saveDraft()}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
            >
              {editingId ? webT(newer ? "common.keptTextReplace" : "settings.projects.scripts.save") : webT(removed ? "settings.projects.scripts.saveAsNew" : "settings.projects.scripts.add")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
