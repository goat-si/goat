import type { MemoryDreamReviewState } from "./useMemoryDreamReview.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { SettingsSkeleton } from "../SettingsPageShell.tsx";
import { CARD_SURFACE } from "../../cardSurface.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";

export function MemoryDreamReviewCard({ review }: { readonly review: MemoryDreamReviewState }) {
  const webT = useWebT();
  const locale = useWebLocale();
  const proposalTime = review.proposal
    ? uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, locale).format(new Date(review.proposal.at))
    : null;
  if (review.loading && !review.proposal) {
    return <SettingsSkeleton compact rows={2} label={webT("settings.memory.dreamReview.loading")} />;
  }
  if (review.error && !review.proposal) {
    return (
      <div role="alert" style={{ ...text(12, "var(--goat2-danger)") }}>
        {webT("settings.memory.dreamReview.loadFailed")} {review.error}
        <button type="button" onClick={() => void review.reload()} style={{ font: "inherit", color: "inherit", background: "transparent", border: 0, cursor: "pointer", marginInlineStart: 8, minHeight: 44, textDecoration: "underline" }}>
          {webT("settings.memory.dreamReview.retry")}
        </button>
      </div>
    );
  }
  if (!review.proposal) return null;
  const approvals =
    review.proposal.approvals && review.proposal.approvals.length > 0
      ? review.proposal.approvals
      : [review.proposal];
  const defaultPath = webT("settings.memory.dreamReview.defaultFile");
  const hasMultiple = approvals.length > 1;
  const headingTitle = hasMultiple
    ? webT("settings.memory.dreamReview.titleMulti", { count: String(approvals.length) })
    : approvals[0]?.path === "USER.md"
      ? webT("settings.memory.dreamReview.titleUser")
      : webT("settings.memory.dreamReview.title");
  return (
    <section
      aria-label={headingTitle}
      data-memory-dream-review=""
      style={{
        ...CARD_SURFACE,
        display: "flex",
        flexDirection: "column",
        gap: 12,
        padding: 16,
      }}
    >
      <div style={{ display: "flex", alignItems: "baseline", gap: 8, flexWrap: "wrap" }}>
        <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{webT("settings.memory.dreamReview.proposed")}</h2>
        <span data-memory-dream-review-pending="" style={{ ...text(12, MUTED), marginInlineStart: "auto" }}>
          {proposalTime ? webT("settings.memory.dreamReview.proposedAt", { time: proposalTime }) : webT("settings.memory.dreamReview.pendingBadge")}
        </span>
      </div>
      <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.memory.dreamReview.description")}</p>
      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        {approvals.map((item, idx) => (
          <div key={`${item.path ?? "l1"}-${idx}`} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span data-memory-dream-review-path={item.path ?? defaultPath}
              style={{ ...text(12, MUTED, 500), fontFamily: "var(--font-mono)", overflowWrap: "anywhere" }}>
              {item.path ?? defaultPath}
            </span>
            <pre
              data-memory-dream-review-diff={item.path ?? ""}
              style={{
                ...text(12, INK),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                margin: 0,
                maxHeight: 320,
                overflow: "auto",
                padding: 12,
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                backgroundColor: "var(--surface-code-well)",
                whiteSpace: "pre-wrap",
                overflowWrap: "anywhere",
              }}
            >
              {item.unifiedDiff}
            </pre>
          </div>
        ))}
      </div>
      {review.error ? (
        <div role="alert" style={{ ...text(12, "var(--goat2-danger)") }}>
          {review.error}
          <button type="button" onClick={() => void review.reload()} style={{ font: "inherit", color: "inherit", background: "transparent", border: 0, cursor: "pointer", marginInlineStart: 8, textDecoration: "underline" }}>
            {webT("settings.memory.dreamReview.retry")}
          </button>
        </div>
      ) : null}
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
        <button
          type="button"
          data-memory-dream-review-dismiss=""
          disabled={review.resolving}
          onClick={() => void review.resolve(false)}
          style={{ boxSizing: "border-box", cursor: review.resolving ? "default" : "pointer", minHeight: 36, paddingBlock: 8, paddingInline: 12, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", background: "transparent", border: "thin solid var(--border-strong)", ...text(12, MUTED, 500) }}
        >
          {webT("settings.memory.dreamReview.dismiss")}
        </button>
        <button
          type="button"
          data-memory-dream-review-approve=""
          disabled={review.resolving}
          onClick={() => void review.resolve(true)}
          style={{ boxSizing: "border-box", cursor: review.resolving ? "default" : "pointer", minHeight: 36, paddingBlock: 8, paddingInline: 12, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", border: "thin solid transparent", background: "var(--fg-primary)", ...text(12, "var(--fg-on-primary)", 600) }}
        >
          {review.resolving ? webT("settings.memory.dreamReview.resolving") : webT("settings.memory.dreamReview.approve")}
        </button>
      </div>
    </section>
  );
}
