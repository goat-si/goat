import { useState } from "react";
import { HostErrorText } from "../../i18n/HostErrorText";
import type { MemoryFileDocument, MemoryFileEntry } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { MemoryFileHeader } from "./MemoryFileHeader.tsx";
import { MemoryFileHistory } from "./MemoryFileHistory.tsx";
import { AlertTriangleIcon, SparklesIcon } from "./memoryIcons.tsx";
import { MemoryMarkdown } from "./MemoryMarkdown.tsx";
import { dreamStageLabel } from "./memoryPageHelpers.ts";
import { dropLeadingTitleHeading, prepareMemoryReadView } from "./memoryReaderModel.ts";
import "./memoryStyles.css";

export interface MemoryFileViewProps {
  readonly file: MemoryFileDocument | null;
  /** The tree entry for `file` (host title/subtitle); the header falls back to frontmatter, then path. */
  readonly entry?: MemoryFileEntry | undefined;
  readonly loading: boolean;
  readonly loadingHistory: boolean;
  readonly error: string | null;
  readonly showHistory: boolean;
  readonly nowMs?: number | undefined;
  readonly dreamStage?: string | null | undefined;
  readonly removing?: boolean | undefined;
  readonly onToggleHistory: () => void;
  readonly onEdit: () => void;
  readonly onRemoveFile?: (() => void) | undefined;
  readonly onOpenEffectivePrompt?: (() => void) | undefined;
  readonly onForgetFile: () => void;
  readonly onResetBotMemory?: (() => void) | undefined;
  readonly onForgetHistoryLine: (sentence: string) => void;
  readonly onSelectFile?: ((path: string) => void) | undefined;
  readonly onRetry?: (() => void) | undefined;
}

function MemoryFileError({
  message,
  onRetry,
}: {
  readonly message: string;
  readonly onRetry?: (() => void) | undefined;
}) {
  const webT = useWebT();
  return (
    <div
      role="alert"
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 10,
        flexWrap: "wrap",
        ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))"),
      }}
    >
      <HostErrorText message={message} />
      {onRetry ? <Button onClick={onRetry}>{webT("settings.memory.retry")}</Button> : null}
    </div>
  );
}

export function MemoryFileView({
  file,
  entry,
  loading,
  loadingHistory,
  error,
  showHistory,
  nowMs,
  dreamStage,
  removing,
  onToggleHistory,
  onEdit,
  onRemoveFile,
  onOpenEffectivePrompt,
  onForgetFile,
  onResetBotMemory,
  onForgetHistoryLine,
  onSelectFile,
  onRetry,
}: MemoryFileViewProps) {
  const webT = useWebT();
  const [confirmRemovePath, setConfirmRemovePath] = useState<string | null>(null);

  if (loading && !file) {
    return (
      <div
        data-memory-file-view-loading=""
        style={{ padding: "18px 12px", display: "flex", flexDirection: "column", gap: 10 }}
      >
        <div className="memory-skeleton" style={{ height: 20, width: "42%" }} />
        <div className="memory-skeleton" style={{ height: 14, width: "75%" }} />
        <div className="memory-skeleton" style={{ height: 14, width: "68%" }} />
        <span style={text(13, MUTED)}>{webT("settings.memory.file.loading")}</span>
      </div>
    );
  }

  if (!file) {
    return (
      <div
        data-memory-file-view-empty=""
        style={{
          padding: "24px 12px",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        {error ? (
          <MemoryFileError message={error} onRetry={onRetry} />
        ) : (
          <span style={text(13, MUTED)}>{webT("settings.memory.file.selectPrompt")}</span>
        )}
      </div>
    );
  }

  const readView = prepareMemoryReadView(file.content);
  const entryTitle = entry?.path === file.path ? (entry.title?.trim() ?? "") : "";
  const displayTitle = entryTitle.length > 0 ? entryTitle : readView.title;
  const readBody = dropLeadingTitleHeading(readView.body, displayTitle);
  const showRemoveConfirm = Boolean(onRemoveFile) && confirmRemovePath === file.path;
  const activeDreamStage = dreamStage?.trim() ? dreamStage.trim() : null;

  return (
    <article
      aria-label={displayTitle ?? file.path}
      data-memory-file-view=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 14,
        minWidth: 0,
      }}
    >
      <MemoryFileHeader
        file={file}
        displayTitle={displayTitle}
        nowMs={nowMs}
        showHistory={showHistory}
        removing={removing}
        onEdit={onEdit}
        onOpenEffectivePrompt={onOpenEffectivePrompt}
        onToggleHistory={onToggleHistory}
        onToggleRemoveConfirm={
          onRemoveFile ? () => setConfirmRemovePath((cur) => (cur === file.path ? null : file.path)) : undefined
        }
        onForgetFile={onForgetFile}
        onResetBotMemory={onResetBotMemory}
      />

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

      {showRemoveConfirm ? (
        <div
          role="alert"
          data-memory-remove-confirm=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
            padding: "10px 12px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <span style={text(12, INK, 500)}>{webT("settings.memory.file.removeConfirm")}</span>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <Button disabled={Boolean(removing)} onClick={() => setConfirmRemovePath(null)}>
              {webT("settings.memory.tree.cancel")}
            </Button>
            <button
              type="button"
              data-memory-confirm-remove=""
              disabled={removing}
              onClick={() => {
                setConfirmRemovePath(null);
                onRemoveFile?.();
              }}
              style={{
                all: "unset",
                boxSizing: "border-box",
                display: "inline-flex",
                alignItems: "center",
                height: 28,
                paddingInline: 10,
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                backgroundColor: INK,
                cursor: removing ? "default" : "pointer",
                opacity: removing ? 0.55 : 1,
              }}
            >
              <span style={{ ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 500), whiteSpace: "nowrap" }}>
                {removing
                  ? webT("settings.memory.file.removing")
                  : webT("settings.memory.file.confirmRemove")}
              </span>
            </button>
          </div>
        </div>
      ) : null}

      {error ? <MemoryFileError message={error} onRetry={onRetry} /> : null}

      {file.conflicts.length > 0
        ? (() => {
            const firstConflict = file.conflicts[0];
            return (
              <div
                role="status"
                data-memory-file-conflicts=""
                style={{
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  border: "1px solid var(--goat2-status-warn, #C27A0E)",
                  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                  padding: "8px 10px",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  flexWrap: "wrap",
                }}
              >
                <span
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    color: "var(--goat2-status-warn, #C27A0E)",
                    ...text(12, "var(--goat2-status-warn, #C27A0E)", 500),
                    fontVariantNumeric: "tabular-nums",
                  }}
                >
                  <AlertTriangleIcon size={14} />
                  {file.conflicts.length === 1
                    ? webT("settings.memory.file.conflictOne")
                    : webT("settings.memory.file.conflictOther", { count: file.conflicts.length })}
                </span>
                {onSelectFile && firstConflict ? (
                  <Button onClick={() => onSelectFile(firstConflict)}>
                    {webT("settings.memory.file.openConflict")}
                  </Button>
                ) : null}
              </div>
            );
          })()
        : null}

      <MemoryMarkdown body={readBody} />

      <MemoryFileHistory
        file={file}
        nowMs={nowMs}
        showHistory={showHistory}
        loadingHistory={loadingHistory}
        onForgetLine={onForgetHistoryLine}
      />
    </article>
  );
}
