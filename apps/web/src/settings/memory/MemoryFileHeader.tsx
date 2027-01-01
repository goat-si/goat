// The top of an open memory file: its name, where it applies, and the actions on it.
import type { ButtonHTMLAttributes, CSSProperties, ReactNode } from "react";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { BanIcon, ClockIcon, EditIcon, EyeIcon, TrashIcon } from "./memoryIcons.tsx";
import { formatMemoryBytes, formatRelativeMemoryTime } from "./memoryViewModel.ts";

const DANGER_TEXT = "var(--goat2-danger-text, var(--goat2-danger, #B42318))";

const ACTION_CHIP_STYLE: CSSProperties = {
  all: "unset",
  boxSizing: "border-box",
  display: "inline-flex",
  alignItems: "center",
  gap: 5,
  height: 28,
  paddingInline: 10,
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  cursor: "pointer",
  boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
  flexShrink: 0,
};

function HeaderChip({
  icon,
  label,
  labelColor = INK,
  chipStyle,
  className = "memory-chip-btn",
  ...button
}: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "style" | "children"> & {
  readonly icon: ReactNode;
  readonly label: string;
  readonly labelColor?: string;
  readonly chipStyle?: CSSProperties;
}) {
  return (
    <button type="button" className={className} {...button} style={{ ...ACTION_CHIP_STYLE, color: INK, ...chipStyle }}>
      {icon}
      <span style={{ ...text(12, labelColor, 500), lineHeight: "16px", whiteSpace: "nowrap" }}>{label}</span>
    </button>
  );
}

export function MemoryFileHeader({
  file,
  displayTitle,
  nowMs,
  showHistory,
  removing,
  onEdit,
  onOpenEffectivePrompt,
  onToggleHistory,
  onToggleRemoveConfirm,
  onForgetFile,
  onResetBotMemory,
}: {
  readonly file: MemoryFileDocument;
  readonly displayTitle: string | null;
  readonly nowMs?: number | undefined;
  readonly showHistory: boolean;
  readonly removing?: boolean | undefined;
  readonly onEdit: () => void;
  readonly onOpenEffectivePrompt?: (() => void) | undefined;
  readonly onToggleHistory: () => void;
  readonly onToggleRemoveConfirm?: (() => void) | undefined;
  readonly onForgetFile: () => void;
  readonly onResetBotMemory?: (() => void) | undefined;
}) {
  const webT = useWebT();
  const updatedLabel = formatRelativeMemoryTime(file.updatedAt, nowMs);
  const scopeLabel = file.path.startsWith("projects/") ? webT("settings.memory.file.projectScope")
    : file.path.startsWith("threads/") ? webT("settings.memory.file.threadScope")
      : file.path === "MEMORY.md" || file.path === "USER.md" ? webT("settings.memory.file.globalScope") : null;
  const canEdit = file.kind !== "external" && file.kind !== "episodic" && !file.path.startsWith("external/");

  return (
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
          {webT("common.memoryFileUpdated", { time: updatedLabel })} ·{" "}
          {formatMemoryBytes(file.bytes)} ·{" "}
          {file.synced
            ? webT("settings.memory.file.synced")
            : webT("settings.memory.file.localOnly")}
        </span>
      </div>

      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", flex: "0 1 auto", minWidth: 0 }}>
        {canEdit ? <Button onClick={onEdit}>
          <EditIcon size={13} />
          {webT("common.memoryFileEdit")}
        </Button> : null}
        {onOpenEffectivePrompt ? (
          <HeaderChip
            data-memory-effective-prompt-btn=""
            icon={<EyeIcon size={13} />}
            label={webT("settings.memory.file.effectivePrompt")}
            onClick={onOpenEffectivePrompt}
          />
        ) : null}
        <HeaderChip
          aria-expanded={showHistory}
          data-memory-history-toggle=""
          icon={<ClockIcon size={13} />}
          label={webT("settings.memory.file.revisions")}
          onClick={onToggleHistory}
          chipStyle={{ backgroundColor: showHistory ? "var(--goat2-surface-muted, #F3F3F3)" : "transparent" }}
        />
        {onToggleRemoveConfirm && file.kind !== "external" && !file.path.startsWith("external/") ? (
          <HeaderChip
            data-memory-remove-file=""
            icon={<TrashIcon size={13} />}
            label={webT("settings.memory.file.remove")}
            disabled={removing}
            onClick={onToggleRemoveConfirm}
            chipStyle={{ color: MUTED, opacity: removing ? 0.5 : 1, cursor: removing ? "default" : "pointer" }}
          />
        ) : null}
        <HeaderChip
          className="memory-danger-btn"
          data-memory-forget-file=""
          icon={<BanIcon size={13} />}
          label={webT("settings.memory.file.forgetFile")}
          onClick={onForgetFile}
          chipStyle={{ boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset" }}
        />
        {onResetBotMemory ? (
          <HeaderChip
            className="memory-danger-btn"
            data-memory-reset-bot=""
            icon={<TrashIcon size={13} />}
            label={webT("settings.bot.memory.reset")}
            labelColor={DANGER_TEXT}
            onClick={onResetBotMemory}
            chipStyle={{ color: DANGER_TEXT, boxShadow: "var(--border-subtle) 0px 0px 0px 1px inset" }}
          />
        ) : null}
      </div>
    </header>
  );
}
