import { remarkCjkEmphasis } from "@goat2/shared/markdownCjkEmphasis";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useState, type CSSProperties } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import type { Element } from "hast";
import type { MemoryFileDocument, MemoryFileEntry } from "../../host/memory.ts";
import { useWebT, webT } from "../../i18n/index.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import {
  AlertTriangleIcon,
  BanIcon,
  ClockIcon,
  EditIcon,
  EyeIcon,
  SparklesIcon,
  TrashIcon,
} from "./memoryIcons.tsx";
import {
  extractMarkdownCurrentLines,
  extractMarkdownHistoryLines,
  formatMemoryBytes,
  formatRelativeMemoryTime,
  summarizeHistoryEntry,
  type MarkdownHistoryLine,
} from "./memoryViewModel.ts";
import {
  FACT_META_PROPERTIES,
  dropLeadingTitleHeading,
  prepareMemoryReadView,
  remarkMemoryMetadata,
} from "./memoryReaderModel.ts";
import { dreamStageLabel } from "./memoryPageHelpers.ts";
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

const REMARK_PLUGINS = [remarkGfm, remarkCjkEmphasis, remarkMemoryMetadata];

const FACT_BADGE_STYLE: CSSProperties = {
  ...text(12, FAINT),
  display: "inline-flex",
  alignItems: "center",
  height: 18,
  paddingInline: 6,
  marginLeft: 6,
  borderRadius: 999,
  border: "1px solid var(--goat2-border)",
  backgroundColor: "var(--goat2-surface-subtle)",
  fontVariantNumeric: "tabular-nums",
  whiteSpace: "nowrap",
  verticalAlign: "1px",
  maxWidth: "22ch",
  overflow: "hidden",
  textOverflow: "ellipsis",
};

function factProperty(node: Element | undefined, name: string): string | null {
  const value = node?.properties[name];
  return typeof value === "string" && value.length > 0 ? value : null;
}

function MemoryFactBadges({ node }: { readonly node: Element | undefined }) {
  const webT = useWebT();
  const observed = factProperty(node, FACT_META_PROPERTIES.observed);
  const source = factProperty(node, FACT_META_PROPERTIES.source);
  const superseded = factProperty(node, FACT_META_PROPERTIES.superseded);
  if (observed === null && source === null && superseded === null) return null;
  return (
    <span data-memory-fact-badges="" style={{ display: "inline" }}>
      {observed !== null ? (
        <span
          data-memory-fact-observed={observed}
          aria-label={webT("settings.memory.file.factObserved", { date: observed })}
          style={FACT_BADGE_STYLE}
        >
          {observed}
        </span>
      ) : null}
      {superseded !== null ? (
        <span data-memory-fact-superseded={superseded} style={FACT_BADGE_STYLE}>
          {webT("settings.memory.file.factSuperseded", { date: superseded })}
        </span>
      ) : null}
      {source !== null ? (
        <span
          data-memory-fact-source={source}
          aria-label={webT("settings.memory.file.factSource", { source })}
          style={FACT_BADGE_STYLE}
        >
          {source}
        </span>
      ) : null}
    </span>
  );
}

const MARKDOWN_COMPONENTS: Components = {
  h1: ({ children }) => (
    <h1 style={{ ...text(18, INK, 600), lineHeight: 1.3, textWrap: "balance", margin: "0 0 12px" }}>{children}</h1>
  ),
  h2: ({ children }) => (
    <h2
      style={{
        ...text(15, INK, 600),
        lineHeight: 1.35,
        textWrap: "balance",
        margin: "18px 0 10px",
        paddingBottom: 6,
        borderBottom: `1px solid ${LINE}`,
      }}
    >
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 style={{ ...text(14, INK, 600), lineHeight: 1.4, textWrap: "balance", margin: "14px 0 6px" }}>{children}</h3>
  ),
  p: ({ children }) => (
    <p style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", margin: "0 0 10px", overflowWrap: "anywhere" }}>
      {children}
    </p>
  ),
  // Lists keep block layout so their markers show (#5718); memoryStyles.css spaces them and sets the marker style.
  ul: ({ children, className }) => <ul className={className}>{children}</ul>,
  ol: ({ children, className, start }) => (
    <ol className={className} start={start}>
      {children}
    </ol>
  ),
  li: ({ children, className, node }) => (
    <li className={className} style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", overflowWrap: "anywhere" }}>
      {children}
      <MemoryFactBadges node={node} />
    </li>
  ),
  blockquote: ({ children }) => (
    <blockquote
      style={{
        margin: "0 0 12px",
        padding: "10px 12px",
        borderRadius: 8,
        backgroundColor: "var(--goat2-surface-subtle)",
        border: "1px solid var(--goat2-border)",
        color: MUTED,
        lineHeight: 1.55,
        maxWidth: "65ch",
      }}
    >
      {children}
    </blockquote>
  ),
  code: ({ children, className }) => {
    const isBlock = typeof className === "string" && className.includes("language-");
    return (
      <code
        style={{
          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
          fontSize: 12,
          ...(isBlock
            ? { display: "block", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }
            : {
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                padding: "1px 5px",
                borderRadius: 4,
              }),
        }}
      >
        {children}
      </code>
    );
  },
  pre: ({ children }) => (
    <pre
      style={{
        margin: "0 0 10px",
        padding: "10px 12px",
        borderRadius: 8,
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        overflowX: "auto",
      }}
    >
      {children}
    </pre>
  ),
  a: ({ children, href }) => (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      style={{ color: "var(--goat2-accent-blue, #0169CC)", textDecoration: "underline" }}
    >
      {children}
    </a>
  ),
  img: ({ alt, src }) => {
    const label = alt?.trim() ? webT("settings.memory.image.alt", { alt: alt.trim() }) : webT("settings.memory.image.external");
    const safeHref = typeof src === "string" && /^https?:\/\//i.test(src) ? src : null;
    if (safeHref) {
      return (
        <a
          href={safeHref}
          target="_blank"
          rel="noopener noreferrer"
          data-memory-blocked-image=""
          style={{ color: MUTED, textDecoration: "underline" }}
        >
          [{label}]
        </a>
      );
    }
    return (
      <span data-memory-blocked-image="" style={{ color: MUTED }}>
        [{label}]
      </span>
    );
  },
  table: ({ children }) => (
    <div style={{ overflowX: "auto", margin: "0 0 10px" }}>
      <table style={{ width: "100%", borderCollapse: "collapse", ...text(12, INK) }}>{children}</table>
    </div>
  ),
  th: ({ children }) => (
    <th
      style={{
        textAlign: "left",
        padding: "6px 8px",
        borderBottom: "1px solid var(--goat2-border-strong, #DADADA)",
        fontWeight: 600,
      }}
    >
      {children}
    </th>
  ),
  td: ({ children }) => <td style={{ padding: "6px 8px", borderBottom: `1px solid ${LINE}` }}>{children}</td>,
};

const ACTION_CHIP_STYLE: CSSProperties = {
  all: "unset",
  boxSizing: "border-box",
  display: "inline-flex",
  alignItems: "center",
  gap: 5,
  height: 28,
  paddingInline: 10,
  borderRadius: 8,
  cursor: "pointer",
  boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
  flexShrink: 0,
};

const COUNT_PILL_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 999,
  padding: "0 6px",
  fontVariantNumeric: "tabular-nums",
};

function SectionLineList({
  title,
  lines,
  sectionAttr,
  buttonAttr,
  forgetLabel,
  forgetAriaLabel,
  onForgetLine,
}: {
  readonly title: string;
  readonly lines: readonly MarkdownHistoryLine[];
  readonly sectionAttr: "current" | "history";
  readonly buttonAttr: "current" | "history";
  readonly forgetLabel: string;
  readonly forgetAriaLabel: string;
  readonly onForgetLine: (sentence: string) => void;
}) {
  return (
    <section
      aria-label={title}
      {...(sectionAttr === "current"
        ? { "data-memory-current-lines": "" }
        : { "data-memory-history-lines": "" })}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 8,
        paddingTop: 12,
        borderTop: `1px solid ${LINE}`,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <span style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
          {title}
        </span>
        <span style={{ ...text(12, MUTED, 600), ...COUNT_PILL_STYLE }}>{lines.length}</span>
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        {lines.map((line) => (
            <div
              key={line.id}
              {...(sectionAttr === "history"
                ? { "data-memory-history-line": line.id }
                : { "data-memory-current-line": line.id })}
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
                padding: "7px 10px",
                borderRadius: 8,
                border: "1px solid var(--goat2-border, #ECECEC)",
              }}
            >
              <span style={{ ...text(12, INK), overflowWrap: "anywhere", minWidth: 0 }}>{line.text}</span>
              <button
                type="button"
                className="memory-danger-btn"
                aria-label={forgetAriaLabel}
                {...(buttonAttr === "history"
                  ? { "data-memory-forget-history-line": "" }
                  : { "data-memory-forget-current-line": "" })}
                onClick={() => onForgetLine(line.text)}
                style={{
                  appearance: "none",
                  border: "none",
                  boxSizing: "border-box",
                  display: "inline-flex",
                  alignItems: "center",
                  height: 24,
                  margin: 0,
                  paddingBlock: 0,
                  paddingInline: 8,
                  borderRadius: 6,
                  cursor: "pointer",
                  flexShrink: 0,
                  boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
                }}
              >
                <span
                  style={{
                    ...text(12, MUTED, 500),
                    whiteSpace: "nowrap",
                  }}
                >
                  {forgetLabel}
                </span>
              </button>
            </div>
        ))}
      </div>
    </section>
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
            <HostErrorText message={error} />
            {onRetry ? <Button onClick={onRetry}>{webT("settings.memory.retry")}</Button> : null}
          </div>
        ) : (
          <span style={text(13, MUTED)}>{webT("settings.memory.file.selectPrompt")}</span>
        )}
      </div>
    );
  }

  const markdownCurrentLines = extractMarkdownCurrentLines(file.content);
  const markdownHistoryLines = extractMarkdownHistoryLines(file.content);
  const readView = prepareMemoryReadView(file.content);
  const entryTitle = entry?.path === file.path ? (entry.title?.trim() ?? "") : "";
  const displayTitle = entryTitle.length > 0 ? entryTitle : readView.title;
  const readBody = dropLeadingTitleHeading(readView.body, displayTitle);
  const savedHistoryEntries = file.history ?? [];
  const updatedLabel = formatRelativeMemoryTime(file.updatedAt, nowMs);
  const showRemoveConfirm = Boolean(onRemoveFile) && confirmRemovePath === file.path;
  const activeDreamStage = dreamStage?.trim() ? dreamStage.trim() : null;
  const scopeLabel = file.path.startsWith("projects/") ? webT("settings.memory.file.projectScope")
    : file.path.startsWith("threads/") ? webT("settings.memory.file.threadScope")
      : file.path === "MEMORY.md" || file.path === "USER.md" ? webT("settings.memory.file.globalScope") : null;
  const canEdit = file.kind !== "external" && file.kind !== "episodic" && !file.path.startsWith("external/");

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
      <header
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
          paddingBottom: 12,
          borderBottom: `1px solid ${LINE}`,
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
          {displayTitle !== null ? (
            <>
              <h2
                data-memory-file-title=""
                style={{ ...text(15, INK, 600), lineHeight: 1.3, margin: 0, overflowWrap: "anywhere", textWrap: "balance" }}
              >
                {displayTitle}
              </h2>
              <code
                data-memory-file-path=""
                style={{
                  ...text(12, FAINT),
                  fontFamily: "var(--font-mono, ui-monospace, monospace)",
                  overflowWrap: "anywhere",
                }}
              >
                {file.path}
              </code>
            </>
          ) : (
            <code
              data-memory-file-path=""
              style={{
                ...text(14, INK, 600),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                overflowWrap: "anywhere",
              }}
            >
              {file.path}
            </code>
          )}
          <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
            {scopeLabel ? <>{scopeLabel} · </> : null}
            {webT("settings.memory.file.updated", { time: updatedLabel })} ·{" "}
            {formatMemoryBytes(file.bytes)} ·{" "}
            {file.synced
              ? webT("settings.memory.file.synced")
              : webT("settings.memory.file.localOnly")}
          </span>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", flex: "0 1 auto", minWidth: 0 }}>
          {canEdit ? <Button onClick={onEdit}>
            <EditIcon size={13} />
            {webT("settings.memory.file.edit")}
          </Button> : null}
          {onOpenEffectivePrompt ? (
            <button
              type="button"
              className="memory-chip-btn"
              data-memory-effective-prompt-btn=""
              onClick={onOpenEffectivePrompt}
              style={{ ...ACTION_CHIP_STYLE, color: INK }}
            >
              <EyeIcon size={13} />
              <span style={{ ...text(12, INK, 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
                {webT("settings.memory.file.effectivePrompt")}
              </span>
            </button>
          ) : null}
          <button
            type="button"
            className="memory-chip-btn"
            aria-expanded={showHistory}
            data-memory-history-toggle=""
            onClick={onToggleHistory}
            style={{
              ...ACTION_CHIP_STYLE,
              color: INK,
              backgroundColor: showHistory ? "var(--goat2-surface-muted, #F3F3F3)" : "transparent",
            }}
          >
            <ClockIcon size={13} />
            <span style={{ ...text(12, INK, 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
              {webT("settings.memory.file.revisions")}
            </span>
          </button>
          {onRemoveFile && file.kind !== "external" && !file.path.startsWith("external/") ? (
            <button
              type="button"
              className="memory-chip-btn"
              data-memory-remove-file=""
              disabled={removing}
              onClick={() => setConfirmRemovePath((cur) => (cur === file.path ? null : file.path))}
              style={{
                ...ACTION_CHIP_STYLE,
                color: MUTED,
                opacity: removing ? 0.5 : 1,
                cursor: removing ? "default" : "pointer",
              }}
            >
              <TrashIcon size={13} />
              <span style={{ ...text(12, INK, 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
                {webT("settings.memory.file.remove")}
              </span>
            </button>
          ) : null}
          <button
            type="button"
            className="memory-danger-btn"
            data-memory-forget-file=""
            onClick={onForgetFile}
            style={{
              ...ACTION_CHIP_STYLE,
              color: INK,
              boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
            }}
          >
            <BanIcon size={13} />
            <span
              style={{
                ...text(12, INK, 500),
                lineHeight: "16px",
                whiteSpace: "nowrap",
              }}
            >
              {webT("settings.memory.file.forgetFile")}
            </span>
          </button>
          {onResetBotMemory ? (
            <button
              type="button"
              className="memory-danger-btn"
              data-memory-reset-bot=""
              onClick={onResetBotMemory}
              style={{
                ...ACTION_CHIP_STYLE,
                color: "var(--goat2-danger-text, var(--goat2-danger, #B42318))",
                boxShadow: "var(--border-subtle) 0px 0px 0px 1px inset",
              }}
            >
              <TrashIcon size={13} />
              <span
                style={{
                  ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))", 500),
                  lineHeight: "16px",
                  whiteSpace: "nowrap",
                }}
              >
                {webT("settings.bot.memory.reset")}
              </span>
            </button>
          ) : null}
        </div>
      </header>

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
            borderRadius: 8,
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
                borderRadius: 8,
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

      {error ? (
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
          <HostErrorText message={error} />
          {onRetry ? <Button onClick={onRetry}>{webT("settings.memory.retry")}</Button> : null}
        </div>
      ) : null}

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
                  borderRadius: 8,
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

      <div data-memory-markdown-body="" style={{ minWidth: 0 }}>
        <Markdown remarkPlugins={REMARK_PLUGINS} components={MARKDOWN_COMPONENTS}>
          {readBody}
        </Markdown>
      </div>

      {markdownCurrentLines.length > 0 ? (
        <SectionLineList
          title={webT("settings.memory.file.currentSection")}
          lines={markdownCurrentLines}
          sectionAttr="current"
          buttonAttr="current"
          forgetLabel={webT("settings.memory.file.forgetLine")}
          forgetAriaLabel={webT("settings.memory.file.forgetLineAria")}
          onForgetLine={onForgetHistoryLine}
        />
      ) : null}

      {markdownHistoryLines.length > 0 ? (
        <SectionLineList
          title={webT("settings.memory.file.historySection")}
          lines={markdownHistoryLines}
          sectionAttr="history"
          buttonAttr="history"
          forgetLabel={webT("settings.memory.file.forgetLine")}
          forgetAriaLabel={webT("settings.memory.file.forgetLineAria")}
          onForgetLine={onForgetHistoryLine}
        />
      ) : null}

      {showHistory ? (
        <section
          aria-label={webT("settings.memory.file.savedChanges")}
          data-memory-history-panel=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 12,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
              {webT("settings.memory.file.savedChanges")}
            </span>
            {savedHistoryEntries.length > 0 ? (
              <span style={{ ...text(12, MUTED, 600), ...COUNT_PILL_STYLE }}>
                {savedHistoryEntries.length}
              </span>
            ) : null}
          </div>
          {loadingHistory ? (
            <span style={text(12, MUTED)}>{webT("settings.memory.file.loadingHistory")}</span>
          ) : savedHistoryEntries.length === 0 ? (
            <span style={text(12, MUTED)}>{webT("settings.memory.file.noHistory")}</span>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {savedHistoryEntries.map((entry) => {
                const summaryLine = summarizeHistoryEntry(entry);
                return (
                  <div
                    key={entry.revision}
                    data-memory-history-entry={entry.revision}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 3,
                      padding: "7px 10px",
                      borderRadius: 8,
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        flexWrap: "wrap",
                      }}
                    >
                      <code
                        style={{
                          ...text(12, INK, 600),
                          fontFamily: "var(--font-mono, ui-monospace, monospace)",
                        }}
                      >
                        {entry.revision}
                      </code>
                      <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                        {formatRelativeMemoryTime(entry.at, nowMs)} · {entry.actor}
                      </span>
                    </div>
                    <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{summaryLine}</span>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      ) : null}
    </article>
  );
}
