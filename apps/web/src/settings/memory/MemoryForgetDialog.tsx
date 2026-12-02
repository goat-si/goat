import { useEffect, useId } from "react";
import { Button, INK, LINE, MUTED, text } from "../../providers/ui.tsx";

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
  readonly onCancel: () => void;
  readonly onConfirm: (target: MemoryForgetDialogTarget) => void;
}

export function MemoryForgetDialog({
  target,
  busy,
  error,
  onCancel,
  onConfirm,
}: MemoryForgetDialogProps) {
  const titleId = useId();
  const isOpen = target !== null;

  // oxlint-disable-next-line goat/react-effect-budget -- Listen for Escape key on window while the forget confirmation modal is open.
  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, busy, onCancel]);

  if (!target) return null;

  const isFile = target.kind === "file";

  return (
    <div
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
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-memory-forget-dialog=""
        style={{
          width: "100%",
          maxWidth: 440,
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 12,
          boxShadow: "0 12px 32px rgba(0, 0, 0, 0.14)",
          padding: "20px 22px",
          display: "flex",
          flexDirection: "column",
          gap: 14,
        }}
      >
        <h2 id={titleId} style={{ ...text(15, INK, 600), lineHeight: 1.35, textWrap: "balance", margin: 0 }}>
          {isFile ? "Forget this memory file?" : "Forget this history line?"}
        </h2>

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
              borderRadius: 8,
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
                borderRadius: 8,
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
            ? "This removes the file and its saved history from memory. This cannot be undone."
            : "This removes this line from the page and its saved history. This cannot be undone."}
        </p>

        <p style={{ ...text(12, MUTED), lineHeight: 1.55, maxWidth: "65ch", margin: 0 }}>
          Forgetting always works, even when memory storage is full.
        </p>

        {error ? (
          <div role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)") }}>
            {error}
          </div>
        ) : null}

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
            Cancel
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
              borderRadius: 8,
              backgroundColor: "var(--goat2-danger, #D83A3A)",
              cursor: busy ? "default" : "pointer",
              opacity: busy ? 0.6 : 1,
            }}
          >
            <span style={{ ...text(13, "#FFFFFF", 500), lineHeight: "16px", whiteSpace: "nowrap" }}>
              {busy ? "Forgetting…" : "Forget"}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}
