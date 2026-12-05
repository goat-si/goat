import type { LimitRecoveryAction, ThreadCard } from "@goat2/contracts-rs";
import { useEffect, useRef, useState } from "react";
import { useWebT } from "../i18n/index.ts";

export interface UsageLimitRecoveryActionsProps {
  readonly runId: string;
  readonly resetAt: string | null;
  readonly recovery: ThreadCard["limitRecovery"] | null | undefined;
  readonly snoozedUntil: string | null | undefined;
  readonly supported: boolean;
  readonly onChange: (action: LimitRecoveryAction) => Promise<void>;
}

const buttonStyle = {
  backgroundColor: "var(--goat2-bg, #FFFFFF)", border: "1px solid var(--goat2-card-border, #E2E2E2)",
  borderRadius: 6, color: "var(--goat2-ink, #111113)", cursor: "pointer", fontSize: 11,
  fontWeight: 500, lineHeight: "16px", padding: "2px 8px", whiteSpace: "nowrap",
} as const;

export function UsageLimitRecoveryActions({ runId, resetAt, recovery, snoozedUntil, supported, onChange }: UsageLimitRecoveryActionsProps) {
  const tr = useWebT();
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const deadline = resetAt ? Date.parse(resetAt) : NaN;
  // ratchet-allow react-effect-hooks -- Refresh the deadline when it passes or the page returns to visibility.
  useEffect(() => {
    setNow(Date.now());
    if (!Number.isFinite(deadline)) return;
    let timer: ReturnType<typeof setTimeout>;
    const refresh = () => {
      clearTimeout(timer);
      const current = Date.now(); setNow(current);
      if (deadline > current) timer = setTimeout(refresh, Math.min(deadline - current, 2_147_483_647));
    };
    refresh();
    const visible = () => refresh();
    document.addEventListener("visibilitychange", visible);
    return () => { clearTimeout(timer); document.removeEventListener("visibilitychange", visible); };
  }, [deadline]);
  if (!supported || !runId || !Number.isFinite(deadline) || (recovery && (recovery.runId !== runId || !recovery.resetAt || Date.parse(recovery.resetAt) !== deadline))) return null;
  const passed = now >= deadline;
  const scheduled = recovery?.autoResume === true;
  const snoozed = recovery?.snooze === true && !!snoozedUntil && Date.parse(snoozedUntil) === deadline && !passed;
  async function submit(action: LimitRecoveryAction) {
    if (busy.current) return;
    if ((action === "snooze_until_reset" || action === "wake_now") && Date.now() >= deadline) { setNow(Date.now()); return; }
    if (action === "resume_at_reset" && Date.now() >= deadline) { setNow(Date.now()); action = "resume_now"; }
    busy.current = true; setPending(true); setError(null);
    try { await onChange(action); }
    catch (cause) { setError(cause instanceof Error ? cause.message : tr("status.limitRecovery.error")); }
    finally { busy.current = false; setPending(false); }
  }
  return <span style={{ display: "inline-flex", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
    <button type="button" style={buttonStyle} disabled={pending} onClick={() => void submit(scheduled ? "cancel_auto_resume" : passed ? "resume_now" : "resume_at_reset")}>
      {pending ? tr("status.limitRecovery.saving") : scheduled ? tr("status.limitRecovery.cancel") : passed ? tr("status.limitRecovery.resumeNow") : tr("status.limitRecovery.resumeAtReset")}
    </button>
    {!passed && <button type="button" style={buttonStyle} disabled={pending} onClick={() => void submit(snoozed ? "wake_now" : "snooze_until_reset")}>
      {pending ? tr("status.limitRecovery.saving") : snoozed ? tr("status.limitRecovery.wake") : tr("status.limitRecovery.snooze")}
    </button>}
    {error && <span role="alert">{error}</span>}
  </span>;
}
