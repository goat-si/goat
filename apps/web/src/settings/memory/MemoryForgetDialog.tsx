import { HostErrorText } from "../../i18n/HostErrorText";
import { useEffect, useId, useRef } from "react";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { AlertTriangleIcon, BanIcon } from "./memoryIcons.tsx";
import { attachModalFocusTrap } from "./memoryPageHelpers.ts";
import type { MemoryForgetPurgeScope } from "./memoryViewModel.ts";
import "./memoryStyles.css";

export type MemoryForgetDialogTarget =
  | { readonly kind: "file"; readonly path: string }
  | {
      readonly kind: "sentence";
      readonly path: string;
      readonly sentence: string;
    };

export interface MemoryForgetDialogProps {
  readonly target: MemoryForgetDialogTarget | null;
  readonly busy: boolean;
  readonly error: string | null;
  readonly purgeScope?: MemoryForgetPurgeScope | null | undefined;
  readonly hasGitDir?: boolean | undefined;
  readonly onCancel: () => void;
  readonly onConfirm: (target: MemoryForgetDialogTarget) => void;
}

export function MemoryForgetDialog({
  target,
  busy,
  error,
  purgeScope,
  hasGitDir,
  onCancel,
  onConfirm,
}: MemoryForgetDialogProps) {
  const webT = useWebT();
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const isOpen = target !== null;

  // oxlint-disable-next-line goat/react-effect-budget -- Manage keyboard focus entry, Tab trap, Escape dismissal, and focus restore while the forget confirmation modal is open.
  useEffect(() => {
    if (!isOpen) return;
    const detachFocus = dialogRef.current ? attachModalFocusTrap(dialogRef.current) : undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      detachFocus?.();
    };
  }, [isOpen, busy, onCancel]);

  if (!target) return null;

  const isFile = target.kind === "file";
  const showGitWarning = Boolean(hasGitDir || purgeScope?.hasGitDir);

  return (
    <div
      data-memory-modal=""
      data-memory-forget-backdrop=""
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onCancel();
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 20,
        backgroundColor: "rgba(0, 0, 0, 0.35)",
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-memory-forget-dialog=""
        style={{
          width: "100%",
          maxWidth: 460,
          maxHeight: "100%",
          boxSizing: "border-box",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: "var(--radius-row)",
          boxShadow: "0 12px 32px rgba(0, 0, 0, 0.14)",
          padding: "20px 22px",
          display: "flex",
          flexDirection: "column",
          gap: 14,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8, color: "var(--goat2-danger, #D83A3A)" }}>
          <BanIcon size={16} />
          <h2 id={titleId} style={{ ...text(15, INK, 600), lineHeight: 1.35, textWrap: "balance", margin: 0 }}>
            {isFile
              ? webT("settings.memory.forget.fileTitle")
              : webT("settings.memory.forget.lineTitle")}
          </h2>
        </div>

        <div style={{ display: "grid", gap: 14, minHeight: 0, overflowY: "auto", overscrollBehavior: "contain" }}>
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 8,
            }}
          >
            <div
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                padding: "8px 10px",
              }}
            >
              <code
                style={{
                  ...text(12, INK, 500),
                  fontFamily: "var(--font-mono, ui-monospace, monospace)",
                  overflowWrap: "anywhere",
                }}
              >
                {target.path}
              </code>
            </div>
            {target.kind === "sentence" ? (
              <blockquote
                style={{
                  margin: 0,
                  padding: "10px 12px",
                  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                  backgroundColor: "var(--goat2-surface-subtle)",
                  border: "1px solid var(--goat2-border)",
                  ...text(12, MUTED),
                  lineHeight: 1.55,
                  maxWidth: "65ch",
                  overflowWrap: "anywhere",
                }}
              >
                “{target.sentence}”
              </blockquote>
            ) : null}
          </div>

          <p style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", margin: 0 }}>
            {isFile
              ? webT("settings.memory.forget.fileBody")
              : webT("settings.memory.forget.lineBody")}
          </p>

          {purgeScope ? (
            <div
              data-memory-forget-scope=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                padding: "8px 10px",
                ...text(12, INK, 500),
                lineHeight: 1.5,
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {webT("settings.memory.forget.scopeSummary", {
                files: purgeScope.fileCount,
                versions: purgeScope.historyVersionCount,
                synced: purgeScope.syncedDeviceCount,
                total: purgeScope.totalDeviceCount,
              })}
            </div>
          ) : null}

          {showGitWarning ? (
            <div
              role="status"
              data-memory-forget-git-warning=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-status-warn, #C27A0E)",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                padding: "9px 11px",
                display: "flex",
                alignItems: "flex-start",
                gap: 8,
                color: "var(--goat2-status-warn, #C27A0E)",
              }}
            >
              <AlertTriangleIcon size={15} style={{ marginTop: 1 }} />
              <span style={{ ...text(12, "var(--goat2-status-warn, #C27A0E)", 500), lineHeight: 1.5 }}>
                {webT("settings.memory.forget.gitWarning")}
              </span>
            </div>
          ) : null}

          <p style={{ ...text(12, MUTED), lineHeight: 1.55, maxWidth: "65ch", margin: 0 }}>
            {webT("settings.memory.forget.alwaysWorks")}
          </p>

          {error ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={error} />
            </div>
          ) : null}
        </div>

        <div
          style={{
            display: "flex",
            justifyContent: "flex-end",
            gap: 8,
            paddingTop: 10,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <Button disabled={busy} onClick={onCancel}>
            {webT("settings.memory.editor.cancel")}
          </Button>
          <button
            type="button"
            disabled={busy}
            data-memory-forget-confirm=""
            onClick={() => onConfirm(target)}
            style={{
              all: "unset",
              boxSizing: "border-box",
              display: "flex",
              alignItems: "center",
              height: 28,
              paddingInline: 12,
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              backgroundColor: "var(--danger-fill)",
              cursor: busy ? "default" : "pointer",
              opacity: busy ? 0.6 : 1,
            }}
          >
            <span style={{ ...text(13, "var(--fg-on-danger)", 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
              {busy
                ? webT("settings.memory.forget.busy")
                : webT("settings.memory.forget.confirm")}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}
