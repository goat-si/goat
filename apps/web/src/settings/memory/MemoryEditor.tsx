import { useEffect, useRef, useState } from "react";
import type { MemoryFileKind } from "../../host/memory.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { evaluateFileSize, needsShrinkConfirmation } from "./memoryViewModel.ts";

export interface MemoryEditConflict {
  readonly currentRevision: string;
  readonly currentContent: string;
}

export interface MemoryEditorProps {
  readonly path: string;
  readonly kind?: MemoryFileKind | undefined;
  readonly initialContent: string;
  readonly saving: boolean;
  readonly error: string | null;
  readonly conflict: MemoryEditConflict | null;
  readonly requireShrinkConfirm: boolean;
  readonly pendingDiscardPath?: string | null | undefined;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
  readonly onConfirmDiscard?: (() => void) | undefined;
  readonly onCancelDiscard?: (() => void) | undefined;
  readonly onCancel: () => void;
  readonly onSave: (content: string, options?: { readonly allowShrink?: boolean }) => void;
  readonly onLoadTheirs: () => void;
  readonly onKeepMine: (content: string) => void;
  readonly onDismissShrinkPrompt: () => void;
}

export function MemoryEditor({
  path,
  kind,
  initialContent,
  saving,
  error,
  conflict,
  requireShrinkConfirm,
  pendingDiscardPath,
  onDirtyChange,
  onConfirmDiscard,
  onCancelDiscard,
  onCancel,
  onSave,
  onLoadTheirs,
  onKeepMine,
  onDismissShrinkPrompt,
}: MemoryEditorProps) {
  const [draft, setDraft] = useState(initialContent);
  const [localShrinkPrompt, setLocalShrinkPrompt] = useState(false);

  const updateDraft = (next: string, baseContent = initialContent) => {
    setDraft(next);
    onDirtyChange?.(next !== baseContent);
  };

  const sizeInfo = evaluateFileSize(path, draft, kind);
  const showShrinkPrompt = requireShrinkConfirm || localShrinkPrompt;
  const canSave = !saving && !sizeInfo.overCap && conflict === null;

  const attemptSave = () => {
    if (!canSave) return;
    if (needsShrinkConfirmation(initialContent, draft)) {
      setLocalShrinkPrompt(true);
      return;
    }
    onSave(draft);
  };

  const attemptSaveRef = useRef(attemptSave);
  attemptSaveRef.current = attemptSave;

  // oxlint-disable-next-line goat/react-effect-budget -- Listen for Cmd/Ctrl+S keyboard shortcut while the markdown editor is mounted.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
        event.preventDefault();
        attemptSaveRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const handleLoadTheirs = () => {
    if (!conflict) return;
    updateDraft(conflict.currentContent, conflict.currentContent);
    setLocalShrinkPrompt(false);
    onDismissShrinkPrompt();
    onLoadTheirs();
  };

  const handleKeepMine = () => {
    if (!conflict || saving || sizeInfo.overCap) return;
    onKeepMine(draft);
  };

  const handleSaveAnyway = () => {
    if (saving || sizeInfo.overCap) return;
    setLocalShrinkPrompt(false);
    onSave(draft, { allowShrink: true });
  };

  const handleKeepEditing = () => {
    setLocalShrinkPrompt(false);
    onDismissShrinkPrompt();
  };

  return (
    <section
      aria-label={`Editing ${path}`}
      data-memory-editor=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 12,
        minHeight: 0,
        flex: "1 1 0%",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
          paddingBottom: 10,
          borderBottom: `1px solid ${LINE}`,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0, flexWrap: "wrap" }}>
          <code
            style={{
              ...text(13, INK, 600),
              fontFamily: "var(--font-mono, ui-monospace, monospace)",
              overflowWrap: "anywhere",
            }}
          >
            {path}
          </code>
          <span
            data-memory-byte-counter=""
            style={{
              ...text(12, sizeInfo.overCap ? "var(--goat2-danger, #D83A3A)" : FAINT, sizeInfo.overCap ? 600 : undefined),
              whiteSpace: "nowrap",
            }}
          >
            {sizeInfo.label}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
          <Button disabled={saving} onClick={onCancel}>
            Cancel
          </Button>
          <Button primary disabled={!canSave} onClick={attemptSave}>
            {saving ? "Saving…" : "Save"}
          </Button>
        </div>
      </div>

      {pendingDiscardPath ? (
        <div
          role="alert"
          data-memory-discard-confirm=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 10,
            padding: "12px 14px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <span style={text(13, INK, 500)}>
            You have unsaved changes. Discard edits and open {pendingDiscardPath}?
          </span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <Button disabled={saving} onClick={() => onCancelDiscard?.()}>
              Keep editing
            </Button>
            <Button primary disabled={saving} onClick={() => onConfirmDiscard?.()}>
              Discard changes
            </Button>
          </div>
        </div>
      ) : null}

      {conflict ? (() => {
        const deletedRemotely =
          conflict.currentRevision === "" && conflict.currentContent === "";
        return (
          <div
            role="alert"
            data-memory-conflict-banner=""
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-status-warn, #C27A0E)",
              borderRadius: 10,
              padding: "12px 14px",
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
          >
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <div style={text(13, "var(--goat2-status-warn, #C27A0E)", 600)}>
                {deletedRemotely
                  ? "Deleted on another device while you were editing"
                  : "Changed on another device while you were editing"}
              </div>
              <div style={text(12, MUTED)}>
                {deletedRemotely
                  ? "This page was removed while you were editing. Keep your edits to recreate it, or cancel."
                  : "Load the latest version from that device, or keep your edits and save them on top."}
              </div>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {!deletedRemotely ? (
                <Button disabled={saving} onClick={handleLoadTheirs}>
                  Load theirs
                </Button>
              ) : null}
              <Button primary disabled={saving || sizeInfo.overCap} onClick={handleKeepMine}>
                Keep mine
              </Button>
            </div>
          </div>
        );
      })() : null}

      {showShrinkPrompt ? (
        <div
          role="alert"
          data-memory-shrink-confirm=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 10,
            padding: "12px 14px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <span style={text(13, INK, 500)}>This removes most of the page. Save anyway?</span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <Button disabled={saving} onClick={handleKeepEditing}>
              Keep editing
            </Button>
            <Button primary disabled={saving || sizeInfo.overCap} onClick={handleSaveAnyway}>
              Save anyway
            </Button>
          </div>
        </div>
      ) : null}

      {sizeInfo.overCap && sizeInfo.errorText ? (
        <div role="alert" data-memory-cap-error="" style={text(12, "var(--goat2-danger, #D83A3A)", 500)}>
          {sizeInfo.errorText}
        </div>
      ) : null}

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          {error}
        </div>
      ) : null}

      <textarea
        aria-label="Edit memory file"
        data-memory-editor-textarea=""
        value={draft}
        disabled={saving}
        onChange={(event) => {
          updateDraft(event.target.value);
          if (localShrinkPrompt) setLocalShrinkPrompt(false);
          if (requireShrinkConfirm) onDismissShrinkPrompt();
        }}
        onKeyDown={(event) => {
          if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
            event.preventDefault();
            attemptSave();
          }
        }}
        spellCheck={false}
        style={{
          boxSizing: "border-box",
          width: "100%",
          minHeight: 320,
          flex: "1 1 0%",
          resize: "vertical",
          padding: "12px 14px",
          borderRadius: 8,
          border: `1px solid ${sizeInfo.overCap ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-border-strong, #DADADA)"}`,
          backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
          color: INK,
          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
          fontSize: 12.5,
          lineHeight: "19px",
          outline: "none",
        }}
      />

      <div style={text(11, FAINT)}>
        Press ⌘S or Ctrl+S to save.
      </div>
    </section>
  );
}
