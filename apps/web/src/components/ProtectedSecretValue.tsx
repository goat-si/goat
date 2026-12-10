import { useEffect, useRef, useState } from "react";
import { sanitizeAccessibleSecretLabel } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { useProtectedSecret } from "../lib/useProtectedSecret.ts";

const MASKED_TOKEN_PLACEHOLDER = "••••••••••••";
const COPY_FEEDBACK_MS = 1800;

export interface ProtectedSecretValueProps {
  readonly value: string;
  readonly label?: string | undefined;
  readonly allowCopy?: boolean | undefined;
  readonly disabled?: boolean | undefined;
}

function EyeGlyph({ hidden }: { readonly hidden: boolean }) {
  return hidden ? (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M17.94 17.94A10.94 10.94 0 0 1 12 20C5 20 1 12 1 12a21.77 21.77 0 0 1 5.06-6.94" />
      <path d="M9.9 4.24A10.94 10.94 0 0 1 12 4c7 0 11 8 11 8a21.8 21.8 0 0 1-3.17 4.49" />
      <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
      <line x1="1" y1="1" x2="23" y2="23" />
    </svg>
  ) : (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

function CopyGlyph({ copied }: { readonly copied: boolean }) {
  return copied ? (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <polyline points="20 6 9 17 4 12" />
    </svg>
  ) : (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="9" y="9" width="13" height="13" rx="2" ry="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  );
}

/**
 * Reusable 4-layer protected secret/token display & copy control for Web auth and secret cards.
 * - Masked by default; never renders raw secret material into DOM attributes, `title`, or `aria-label`.
 * - 500ms clickjacking-defense arming delay on mount and after returning from blur/backgrounding.
 * - 60s auto-hide timer with neutral `tabular-nums` countdown and immediate blur/background re-mask.
 * - Neutral Recessed Precision controls (monochrome ink, zero one-sided accent bars).
 */
export function ProtectedSecretValue({
  value,
  label,
  allowCopy = false,
  disabled = false,
}: ProtectedSecretValueProps) {
  const t = useWebT();
  const protectedSecret = useProtectedSecret({ active: !disabled && value.length > 0 });
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Clears transient copy confirmation timer when component unmounts.
  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
    };
  }, []);

  const safeLabel = sanitizeAccessibleSecretLabel(label, t("secret.status.maskedAria"), value);

  const handleCopy = async () => {
    if (disabled || !protectedSecret.armed) return;
    const ok = await protectedSecret.copyProtectedValue(value);
    if (!ok) return;
    setCopied(true);
    if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
    copyTimerRef.current = setTimeout(() => {
      setCopied(false);
      copyTimerRef.current = null;
    }, COPY_FEEDBACK_MS);
  };

  return (
    <div
      data-protected-secret={protectedSecret.phase}
      className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/70 bg-background px-2.5 py-2"
    >
      <div className="flex min-w-0 items-center gap-2">
        <span className="text-2xs font-medium text-muted-foreground">{safeLabel}</span>
        <span
          data-protected-secret-value="true"
          aria-label={t("secret.status.maskedAria")}
          onCopy={(event) => {
            if (!protectedSecret.revealed) event.preventDefault();
          }}
          onCut={(event) => event.preventDefault()}
          className={
            protectedSecret.revealed
              ? "min-w-0 break-all font-mono text-sm font-medium tracking-wider text-foreground"
              : "select-none font-mono text-sm tracking-widest text-muted-foreground"
          }
        >
          {protectedSecret.revealed ? value : MASKED_TOKEN_PLACEHOLDER}
        </span>
      </div>

      <div className="flex shrink-0 items-center gap-1.5">
        {protectedSecret.revealed ? (
          <span
            data-protected-auto-hide=""
            className="text-2xs tabular-nums text-muted-foreground"
          >
            {t("secret.status.autoHide", { seconds: protectedSecret.remainingAutoHideSeconds })}
          </span>
        ) : !protectedSecret.armed ? (
          <span className="text-2xs text-muted-foreground">{t("secret.status.arming")}</span>
        ) : null}

        <button
          type="button"
          aria-label={
            protectedSecret.revealed
              ? t("secret.action.hideSecretAria")
              : t("secret.action.showSecretAria")
          }
          aria-pressed={protectedSecret.revealed}
          data-protected-arming={!protectedSecret.armed ? "true" : undefined}
          disabled={disabled || !protectedSecret.armed}
          onClick={protectedSecret.toggleReveal}
          className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-card px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:cursor-not-allowed disabled:opacity-45"
        >
          <EyeGlyph hidden={protectedSecret.revealed} />
          <span>
            {protectedSecret.revealed ? t("secret.action.hide") : t("secret.action.show")}
          </span>
        </button>

        {allowCopy ? (
          <button
            type="button"
            aria-label={t("secret.action.copyValueAria")}
            data-protected-arming={!protectedSecret.armed ? "true" : undefined}
            disabled={disabled || !protectedSecret.armed || value.length === 0}
            onClick={() => void handleCopy()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border bg-card px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:cursor-not-allowed disabled:opacity-45"
          >
            <CopyGlyph copied={copied} />
            <span>{copied ? t("secret.action.copiedValue") : t("secret.action.copyValue")}</span>
          </button>
        ) : null}
      </div>
    </div>
  );
}
