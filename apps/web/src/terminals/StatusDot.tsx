// A terminal's status mark (lane T2): the cmux-style attention ring for Needs you (--signal-needs), a solid
// --signal-danger dot for a failed program, a quiet monochrome pulse for Working, and neutral rings for Idle, Exited
// and Offline (FE-COLOR-RESTRAINT-01: hue only for live signals).
import "../i18n/groups/terminals.ts";
import { useWebT } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import type { TerminalStatus } from "./terminalsStatus.ts";

export function StatusDot({ status }: { readonly status: TerminalStatus }) {
  const t = useWebT();
  return (
    <span
      // Only Working pulses; it runs while the dot is on screen and the page is awake.
      ref={status === "working" ? observeVisibleAnimation : undefined}
      className="goat-terminals-dot"
      data-status={status}
      role="img"
      aria-label={t(`terminals.status.${status}`)}
    />
  );
}
