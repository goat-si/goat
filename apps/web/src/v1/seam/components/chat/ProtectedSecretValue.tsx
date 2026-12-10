import { useEffect, useRef, useState } from "react";
import { sanitizeAccessibleSecretLabel } from "@goat2/client";
import { useWebT } from "../../../../i18n/index.ts";
import { useProtectedSecret } from "../../../../lib/useProtectedSecret.ts";
import { CheckIcon, CopyIcon, EyeIcon, EyeOffIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";

const MASKED_TOKEN_PLACEHOLDER = "••••••••••••";
const COPY_FEEDBACK_MS = 1800;

export interface ProtectedSecretValueProps {
  readonly value: string;
  readonly label?: string | undefined;
  readonly allowCopy?: boolean | undefined;
  readonly disabled?: boolean | undefined;
}

/**
 * Reusable 4-layer protected secret/token display & copy control for Web handoff and secret cards.
 * - Masked by default; never renders raw secret material into DOM attributes, `title`, or `aria-label`.
 * - 500ms clickjacking-defense arming delay before reveal or copy actions arm.
 * - 60s auto-hide timer with neutral `tabular-nums` countdown and immediate blur/background re-mask.
 * - Neutral Recessed Precision controls (monochrome ink, zero side accent bars).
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
      className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/70 bg-background px-2.5 py-1.5"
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
              ? "min-w-0 break-all font-mono text-xs text-foreground"
              : "select-none font-mono text-xs tracking-widest text-muted-foreground"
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

        <Button
          type="button"
          size="xs"
          variant="outline"
          aria-label={
            protectedSecret.revealed
              ? t("secret.action.hideSecretAria")
              : t("secret.action.showSecretAria")
          }
          aria-pressed={protectedSecret.revealed}
          data-protected-arming={!protectedSecret.armed ? "true" : undefined}
          disabled={disabled || !protectedSecret.armed}
          onClick={protectedSecret.toggleReveal}
        >
          {protectedSecret.revealed ? (
            <EyeOffIcon aria-hidden="true" className="size-3.5" />
          ) : (
            <EyeIcon aria-hidden="true" className="size-3.5" />
          )}
          <span>
            {protectedSecret.revealed ? t("secret.action.hide") : t("secret.action.show")}
          </span>
        </Button>

        {allowCopy ? (
          <Button
            type="button"
            size="xs"
            variant="outline"
            aria-label={t("secret.action.copyValueAria")}
            data-protected-arming={!protectedSecret.armed ? "true" : undefined}
            disabled={disabled || !protectedSecret.armed || value.length === 0}
            onClick={() => void handleCopy()}
          >
            {copied ? (
              <CheckIcon aria-hidden="true" className="size-3.5" />
            ) : (
              <CopyIcon aria-hidden="true" className="size-3.5" />
            )}
            <span>{copied ? t("secret.action.copiedValue") : t("secret.action.copyValue")}</span>
          </Button>
        ) : null}
      </div>
    </div>
  );
}
