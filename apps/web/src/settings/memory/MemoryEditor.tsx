import { HostErrorText } from "../../i18n/HostErrorText";
import { useEffect, useRef, useState } from "react";
import type { MemoryFileKind } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { SparklesIcon } from "./memoryIcons.tsx";
import { evaluateFileSize, needsShrinkConfirmation } from "./memoryViewModel.ts";
import "./memoryStyles.css";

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
  readonly dreamStage?: string | null | undefined;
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
  dreamStage,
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
  const webT = useWebT();
  const [draft, setDraft] = useState(initialContent);
  const [localShrinkPrompt, setLocalShrinkPrompt] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);

  const updateDraft = (next: string, baseContent = initialContent) => {
    setDraft(next);
    onDirtyChange?.(next !== baseContent);
  };

  const sizeInfo = evaluateFileSize(path, draft, kind);
  const showShrinkPrompt = requireShrinkConfirm || localShrinkPrompt;
  const canSave = !saving && !sizeInfo.overCap && conflict === null;
  const activeDreamStage = dreamStage?.trim() ? dreamStage.trim() : null;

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
    setCompareOpen(false);
    onDismissShrinkPrompt();
    onLoadTheirs();
  };

  const handleKeepMine = () => {
    if (!conflict || saving || sizeInfo.overCap) return;
    setCompareOpen(false);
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
      aria-label={webT("settings.memory.editor.editing", { path })}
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
              ...text(
                12,
                sizeInfo.overCap ? "var(--goat2-danger, #D83A3A)" : FAINT,
                sizeInfo.overCap ? 600 : undefined,
              ),
              whiteSpace: "nowrap",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {sizeInfo.label}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
          <Button disabled={saving} onClick={onCancel}>
            {webT("settings.memory.editor.cancel")}
          </Button>
          <Button primary disabled={!canSave} onClick={attemptSave}>
            {saving ? webT("settings.memory.editor.saving") : webT("settings.memory.editor.save")}
          </Button>
        </div>
      </div>

      {activeDreamStage ? (
        <div
          role="status"
          data-memory-dream-banner=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 8,
            padding: "8px 10px",
            display: "flex",
            alignItems: "center",
            gap: 8,
            color: "var(--goat2-status-warn, #C27A0E)",
          }}
        >
          <SparklesIcon size={14} />
          <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
            {webT("settings.memory.file.dreamInProgress", { stage: activeDreamStage })}
          </span>
        </div>
      ) : null}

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
            {webT("settings.memory.editor.discardPrompt", { path: pendingDiscardPath })}
          </span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <Button disabled={saving} onClick={() => onCancelDiscard?.()}>
              {webT("settings.memory.editor.keepEditing")}
            </Button>
            <Button primary disabled={saving} onClick={() => onConfirmDiscard?.()}>
              {webT("settings.memory.editor.discardChanges")}
            </Button>
          </div>
        </div>
      ) : null}

      {conflict
        ? (() => {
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
                      ? webT("settings.memory.editor.conflictDeletedTitle")
                      : webT("settings.memory.editor.conflictChangedTitle")}
                  </div>
                  <div style={text(12, MUTED)}>
                    {deletedRemotely
                      ? webT("settings.memory.editor.conflictDeletedBody")
                      : webT("settings.memory.editor.conflictChangedBody")}
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  {!deletedRemotely ? (
                    <Button disabled={saving} onClick={handleLoadTheirs}>
                      {webT("settings.memory.editor.loadTheirs")}
                    </Button>
                  ) : null}
                  <Button primary disabled={saving || sizeInfo.overCap} onClick={handleKeepMine}>
                    {webT("settings.memory.editor.keepMine")}
                  </Button>
                  {!deletedRemotely ? (
                    <button
                      type="button"
                      className="memory-chip-btn"
                      aria-expanded={compareOpen}
                      data-memory-conflict-compare-toggle=""
                      onClick={() => setCompareOpen((open) => !open)}
                      style={{
                        all: "unset",
                        boxSizing: "border-box",
                        display: "inline-flex",
                        alignItems: "center",
                        height: 28,
                        paddingInline: 10,
                        borderRadius: 8,
                        cursor: "pointer",
                        boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
                        backgroundColor: compareOpen
                          ? "var(--goat2-surface-muted, #F3F3F3)"
                          : "transparent",
                      }}
                    >
                      <span style={{ ...text(12, INK, 500), whiteSpace: "nowrap" }}>
                        {webT("settings.memory.editor.compareToggle")}
                      </span>
                    </button>
                  ) : null}
                </div>

                {!deletedRemotely && compareOpen ? (
                  <div
                    data-memory-conflict-compare=""
                    style={{
                      display: "grid",
                      gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
                      gap: 10,
                      paddingTop: 4,
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                        minWidth: 0,
                      }}
                    >
                      <div style={{ ...text(12, MUTED, 600), textTransform: "uppercase" }}>
                        {webT("settings.memory.editor.yours")}
                      </div>
                      <pre
                        style={{
                          margin: 0,
                          padding: "8px 10px",
                          borderRadius: 8,
                          border: "1px solid var(--goat2-border, #ECECEC)",
                          backgroundColor: "var(--goat2-surface, #FFFFFF)",
                          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
                          fontSize: 12,
                          lineHeight: "17px",
                          color: INK,
                          maxHeight: 220,
                          overflow: "auto",
                          whiteSpace: "pre-wrap",
                          overflowWrap: "anywhere",
                        }}
                      >
                        {draft}
                      </pre>
                    </div>
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                        minWidth: 0,
                      }}
                    >
                      <div style={{ ...text(12, MUTED, 600), textTransform: "uppercase" }}>
                        {webT("settings.memory.editor.theirs")}
                      </div>
                      <pre
                        style={{
                          margin: 0,
                          padding: "8px 10px",
                          borderRadius: 8,
                          border: "1px solid var(--goat2-border, #ECECEC)",
                          backgroundColor: "var(--goat2-surface, #FFFFFF)",
                          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
                          fontSize: 12,
                          lineHeight: "17px",
                          color: INK,
                          maxHeight: 220,
                          overflow: "auto",
                          whiteSpace: "pre-wrap",
                          overflowWrap: "anywhere",
                        }}
                      >
                        {conflict.currentContent}
                      </pre>
                    </div>
                  </div>
                ) : null}
              </div>
            );
          })()
        : null}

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
          <span style={text(13, INK, 500)}>{webT("settings.memory.editor.shrinkPrompt")}</span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <Button disabled={saving} onClick={handleKeepEditing}>
              {webT("settings.memory.editor.keepEditing")}
            </Button>
            <Button primary disabled={saving || sizeInfo.overCap} onClick={handleSaveAnyway}>
              {webT("settings.memory.editor.saveAnyway")}
            </Button>
          </div>
        </div>
      ) : null}

      {sizeInfo.overCap && sizeInfo.errorText ? (
        <div
          role="alert"
          data-memory-cap-error=""
          style={{
            ...text(12, "var(--goat2-danger, #D83A3A)", 500),
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {sizeInfo.errorText}
        </div>
      ) : null}

      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
          <HostErrorText message={error} />
        </div>
      ) : null}

      <textarea
        aria-label={webT("settings.memory.editor.aria")}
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
        }}
      />

      <div style={text(12, FAINT)}>{webT("settings.memory.editor.shortcutHint")}</div>
    </section>
  );
}
