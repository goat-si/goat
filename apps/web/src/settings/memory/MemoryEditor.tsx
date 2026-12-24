import { useLatestRef } from "../../lib/useLatest.ts";
// Settings > Memory Live WYSIWYG document editor powered by @tiptap/react + @tiptap/starter-kit.
// Open editorial canvas: zero raw <textarea>, zero B/I/H2 Word toolbar, zero WYSIWYG/Markdown mode toggle.
// Preserves Cmd/Ctrl+S, byte cap checks (evaluateFileSize), shrink confirmation, discard guard, and conflict resolution.
import { EditorContent, useEditor } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import { useEffect, useRef, useState } from "react";
import type { MemoryFileKind } from "../../host/memory.ts";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT } from "../../i18n/index.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { SparklesIcon } from "./memoryIcons.tsx";
import {
  createMarkdownSourceMap,
  markdownToEditorHtml,
  serializeEditorMarkdown,
  type MarkdownSourceMap,
} from "./memoryMarkdownCodec.ts";
import { evaluateFileSize, needsShrinkConfirmation } from "./memoryViewModel.ts";
import { dreamStageLabel } from "./memoryPageHelpers.ts";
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
  const [baseContent, setBaseContent] = useState(initialContent);
  const [localShrinkPrompt, setLocalShrinkPrompt] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);

  const baseContentRef = useLatestRef(baseContent);
  const localShrinkRef = useLatestRef(localShrinkPrompt);
  const requireShrinkRef = useLatestRef(requireShrinkConfirm);
  const onDirtyChangeRef = useLatestRef(onDirtyChange);
  const onDismissShrinkRef = useLatestRef(onDismissShrinkPrompt);
  // The file as loaded, block by block, so unchanged blocks save byte for byte (frontmatter, fact comments).
  const sourceMapRef = useRef<MarkdownSourceMap | null>(null);

  const updateDraft = (next: string, nextBase?: string) => {
    setDraft(next);
    onDirtyChangeRef.current?.(next !== (nextBase ?? baseContentRef.current));
    if (localShrinkRef.current) setLocalShrinkPrompt(false);
    if (requireShrinkRef.current) onDismissShrinkRef.current();
  };

  const sizeInfo = evaluateFileSize(path, draft, kind);
  const showShrinkPrompt = requireShrinkConfirm || localShrinkPrompt;
  const canSave = !saving && !sizeInfo.overCap && conflict === null;
  const activeDreamStage = dreamStage?.trim() ? dreamStage.trim() : null;

  const attemptSave = () => {
    if (!canSave) return;
    if (needsShrinkConfirmation(baseContent, draft)) {
      setLocalShrinkPrompt(true);
      return;
    }
    onSave(draft);
  };

  const attemptSaveRef = useLatestRef(attemptSave);

  const editor = useEditor({
    extensions: [StarterKit],
    content: markdownToEditorHtml(initialContent),
    editable: !saving,
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": webT("settings.memory.editor.aria"),
        "data-memory-editor-canvas": "",
        class: "memory-wysiwyg-canvas",
      },
      handleKeyDown: (_view, event) => {
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
          event.preventDefault();
          attemptSaveRef.current();
          return true;
        }
        return false;
      },
    },
    onCreate: ({ editor: createdEditor }) => {
      // An edit may already have mapped the loaded document (see onUpdate); never remap an edited one.
      if (sourceMapRef.current === null) sourceMapRef.current = createMarkdownSourceMap(initialContent, createdEditor.getJSON());
    },
    onUpdate: ({ editor: activeEditor, transaction }) => {
      // TipTap emits "create" on a timer; an edit that lands first maps the document it started from.
      if (sourceMapRef.current === null) sourceMapRef.current = createMarkdownSourceMap(baseContentRef.current, transaction.before.toJSON());
      const nextMarkdown = serializeEditorMarkdown(activeEditor.getJSON(), sourceMapRef.current);
      updateDraft(nextMarkdown);
    },
  });

  // oxlint-disable-next-line goat/react-effect-budget -- sync TipTap editable flag with saving state while write is in flight
  useEffect(() => {
    if (editor && editor.isEditable !== !saving) {
      editor.setEditable(!saving);
    }
  }, [editor, saving]);

  // oxlint-disable-next-line goat/react-effect-budget -- Listen for Cmd/Ctrl+S keyboard shortcut while the Live WYSIWYG editor is mounted.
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
    setBaseContent(conflict.currentContent);
    baseContentRef.current = conflict.currentContent;
    setDraft(conflict.currentContent);
    onDirtyChange?.(false);
    editor?.commands.setContent(markdownToEditorHtml(conflict.currentContent), { emitUpdate: false });
    sourceMapRef.current = editor ? createMarkdownSourceMap(conflict.currentContent, editor.getJSON()) : null;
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
      data-memory-editor-engine="tiptap-wysiwyg"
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
          <span data-memory-editor-done="">
            <Button primary disabled={!canSave} onClick={attemptSave}>
              {saving ? webT("settings.memory.editor.saving") : webT("settings.memory.editor.done")}
            </Button>
          </span>
        </div>
      </div>

      {activeDreamStage ? (
        <div
          role="status"
          data-memory-dream-banner=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            padding: "8px 10px",
            display: "flex",
            alignItems: "center",
            gap: 8,
            color: "var(--goat2-status-warn, #C27A0E)",
          }}
        >
          <SparklesIcon size={14} />
          <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
            {webT("settings.memory.file.dreamInProgress", { stage: dreamStageLabel(activeDreamStage, webT) })}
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
            borderRadius: "var(--radius-control)",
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
                  borderRadius: "var(--radius-control)",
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
                        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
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
                          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                          backgroundColor: "var(--surface-code-well)",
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
                          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                          backgroundColor: "var(--surface-code-well)",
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
            borderRadius: "var(--radius-control)",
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

      <div
        data-memory-wysiwyg-shell=""
        data-over-cap={sizeInfo.overCap ? "true" : undefined}
        style={{
          boxSizing: "border-box",
          display: "flex",
          flex: "1 1 0%",
          flexDirection: "column",
          minHeight: 320,
          borderRadius: "var(--radius-control)",
          border: `1px solid ${sizeInfo.overCap ? "var(--goat2-danger, #D83A3A)" : "var(--goat2-border, #ECECEC)"}`,
          backgroundColor: "var(--goat2-canvas, #FFFFFF)",
          padding: "14px 18px",
          overflow: "auto",
        }}
      >
        <EditorContent editor={editor} />
      </div>

      <div style={text(12, FAINT)}>{webT("settings.memory.editor.shortcutHint")}</div>
    </section>
  );
}
