// Reserve color for attention and failure signals under FE-COLOR-RESTRAINT-01.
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
