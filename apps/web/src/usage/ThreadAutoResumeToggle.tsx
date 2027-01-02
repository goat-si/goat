// Opt-in per-thread auto-resume toggle (Spec L1-P2-03): persists per-thread opt-in on the owning
// host without changing the host-wide setting, re-verifying account & device standing at fire time.
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { formatLocalizedResetIn } from "../components/chat/ThreadDetailsTelemetry.tsx";
import { setThreadAutoResumeOptIn, useThreadAutoResumeOptIn } from "./threadAutoResumeStore.ts";
import "./statusBarUsagePopover.css";

export function ThreadAutoResumeToggle({
  threadId,
  resetAt = null,
  now,
}: {
  readonly threadId: string;
  readonly resetAt?: string | null;
  readonly now: number;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const { enabled, pending, error } = useThreadAutoResumeOptIn(threadId);
  const resetCountdown = formatLocalizedResetIn(resetAt, now, locale, t);

  const toggle = () => {
    if (pending) return;
    void setThreadAutoResumeOptIn(threadId, !enabled);
  };

  return (
    <div data-thread-auto-resume="">
      <div data-thread-auto-resume-copy="">
        <span data-thread-auto-resume-title="">
          {t("usage.autoResume.toggleTitle")}
        </span>
        <span data-thread-auto-resume-note="">
          {error
            ? error
            : enabled
              ? resetCountdown
                ? t("usage.autoResume.scheduledWithReset", { reset: resetCountdown })
                : t("usage.autoResume.scheduled")
              : t("usage.autoResume.toggleNote")}
        </span>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={enabled}
        aria-busy={pending || undefined}
        disabled={pending}
        aria-label={t("usage.autoResume.toggleTitle")}
        data-thread-auto-resume-toggle={threadId}
        onClick={toggle}
      >
        <span aria-hidden="true" data-thread-auto-resume-knob="" />
      </button>
    </div>
  );
}
