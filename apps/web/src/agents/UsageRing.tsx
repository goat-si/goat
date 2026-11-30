import { useLayoutEffect, useRef, useState } from "react";
import type { UsageSelection } from "./usageSelection.ts";

/** Below this composer footer width the ring gives its room to the model chip, so the selected model stays readable. */
export const USAGE_RING_MIN_FOOTER_WIDTH = 400;

/** Whether the composer footer around `anchor` is wide enough for the ring; true when it has no footer to measure. */
function useFooterFits(anchor: React.RefObject<HTMLElement | null>) {
  const [fits, setFits] = useState(true);
  useLayoutEffect(() => {
    const footer = anchor.current?.closest<HTMLElement>("[data-chat-composer-footer]");
    if (!footer) return;
    const check = () => setFits(footer.getBoundingClientRect().width >= USAGE_RING_MIN_FOOTER_WIDTH);
    check();
    const observer = new ResizeObserver(check);
    observer.observe(footer);
    return () => observer.disconnect();
  }, [anchor]);
  return fits;
}

export function UsageRing({ usage }: { usage: UsageSelection }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const fits = useFooterFits(anchor);
  const [open, setOpen] = useState(false);
  const [message, setMessage] = useState(false);
  const asOf = usage.checkedAt ? new Date(usage.checkedAt).toLocaleString() : "time unknown";
  const remaining = usage.remainingPercent;
  const percent = remaining !== null && remaining > 0 && remaining < 1 ? "<1" : String(Math.round(remaining ?? 0));
  const detail = usage.state === "value"
    ? `${usage.label ?? "Usage"} · ${percent}% left · ${usage.resetsAt ? `resets ${new Date(usage.resetsAt).toLocaleString()}` : "reset unknown"} · as of ${asOf}`
    : `Usage ${usage.state} · as of ${asOf}`;
  const label = usage.state === "value" ? `Usage ${usage.stale ? "stale, " : ""}${detail}` : `Usage ${usage.state}${usage.stale && usage.state === "unknown" ? ", stale" : ""}`;
  // The anchor stays mounted (zero width when hidden) so the footer can still be measured as it grows again.
  if (!fits) return <span ref={anchor} data-usage-ring-hidden="" style={{ display: "inline-flex", width: 0 }} />;
  return <span ref={anchor} style={{ position: "relative", display: "inline-flex", flexShrink: 0 }}>
    <button type="button" aria-label={label} aria-describedby={open ? "usage-ring-tooltip" : undefined}
      onMouseEnter={() => setOpen(true)} onMouseLeave={() => setOpen(false)} onFocus={() => setOpen(true)} onBlur={() => setOpen(false)}
      onClick={() => setMessage((value) => !value)} style={{ width: 28, height: 28, padding: 0, border: 0, background: "transparent", cursor: "pointer" }}>
      <svg width="28" height="28" viewBox="0 0 28 28" aria-hidden="true">
        <circle cx="14" cy="14" r="10" fill="none" stroke={usage.state === "value" && (usage.exhausted || remaining === 0) ? "#555" : "#dedede"} strokeWidth="3" />
        {usage.state === "value" && <circle cx="14" cy="14" r="10" fill="none" stroke={usage.low && !usage.stale ? "#555" : "#999"} strokeWidth="3" strokeDasharray={`${(remaining ?? 0) / 100 * 62.832} 62.832`} transform="rotate(-90 14 14)" />}
      </svg>
    </button>
    {open && <span id="usage-ring-tooltip" role="tooltip" style={{ position: "absolute", bottom: "100%", right: 0, zIndex: 50, width: "max-content", maxWidth: "min(300px, 80vw)", padding: "6px 8px", background: "#333", color: "white", borderRadius: 6, fontSize: 12 }}>{usage.stale && usage.state === "value" ? "Last reported · " : ""}{detail}</span>}
    {message && <span role="status" style={{ position: "absolute", bottom: "100%", right: 0, zIndex: 51, width: 220, padding: 8, background: "#333", color: "white", borderRadius: 6, fontSize: 12 }}>Usage board is not available yet</span>}
  </span>;
}
