import type { MemoryDreamReviewState } from "./useMemoryDreamReview.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { SettingsSkeleton } from "../SettingsPageShell.tsx";

export function MemoryDreamReviewCard({ review }: { readonly review: MemoryDreamReviewState }) {
  const webT = useWebT();
  const locale = useWebLocale();
  const proposalTime = review.proposal
    ? new Date(review.proposal.at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })
    : null;
  if (review.loading && !review.proposal) {
    return <SettingsSkeleton compact rows={2} label={webT("settings.memory.dreamReview.loading")} />;
  }
  if (review.error && !review.proposal) {
    return (
      <div role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)") }}>
        {webT("settings.memory.dreamReview.loadFailed")} {review.error}
        <button type="button" onClick={() => void review.reload()} style={{ all: "unset", cursor: "pointer", marginInlineStart: 8, minHeight: 44, textDecoration: "underline" }}>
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
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 10,
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        display: "flex",
        flexDirection: "column",
        gap: 12,
        padding: 16,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <span
          data-memory-dream-review-pending=""
          style={{
            ...text(12, MUTED, 600),
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            borderRadius: 999,
            padding: "2px 8px",
          }}
        >
          {webT("settings.memory.dreamReview.pendingBadge")}
        </span>
        {approvals.map((item, idx) =>
          item.path ? (
            <span
              key={`${item.path}-${idx}`}
              data-memory-dream-review-path={item.path}
              style={{
                ...text(12, INK, 500),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-border, #ECECEC)",
                borderRadius: 6,
                padding: "2px 7px",
              }}
            >
              {item.path}
            </span>
          ) : null,
        )}
        <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{headingTitle}</h2>
      </div>
      <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.memory.dreamReview.description")}</p>
      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        {approvals.map((item, idx) => (
          <div key={`${item.path ?? "l1"}-${idx}`} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            {hasMultiple && item.path ? (
              <span
                style={{
                  ...text(12, MUTED, 600),
                  fontFamily: "var(--font-mono, ui-monospace, monospace)",
                }}
              >
                {item.path}
              </span>
            ) : null}
            <pre
              data-memory-dream-review-diff={item.path ?? ""}
              style={{
                ...text(12, INK),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                margin: 0,
                maxHeight: 320,
                overflow: "auto",
                padding: 12,
                borderRadius: 8,
                backgroundColor: "var(--goat2-surface-muted, #F7F7F7)",
                border: "1px solid var(--goat2-border, #ECECEC)",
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
        <div role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)") }}>
          {review.error}
          <button type="button" onClick={() => void review.reload()} style={{ all: "unset", cursor: "pointer", marginInlineStart: 8, textDecoration: "underline" }}>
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
          style={{ all: "unset", boxSizing: "border-box", cursor: review.resolving ? "default" : "pointer", minHeight: 36, padding: "8px 12px", borderRadius: 8, border: "1px solid var(--goat2-border-strong, #DADADA)", ...text(12, MUTED, 500) }}
        >
          {webT("settings.memory.dreamReview.dismiss")}
        </button>
        <button
          type="button"
          data-memory-dream-review-approve=""
          disabled={review.resolving}
          onClick={() => void review.resolve(true)}
          style={{ all: "unset", boxSizing: "border-box", cursor: review.resolving ? "default" : "pointer", minHeight: 36, padding: "8px 12px", borderRadius: 8, border: "1px solid var(--goat2-border-strong, #DADADA)", ...text(12, INK, 600) }}
        >
          {review.resolving ? webT("settings.memory.dreamReview.resolving") : webT("settings.memory.dreamReview.approve")}
        </button>
      </div>
      {proposalTime ? <span style={{ ...text(12, FAINT), margin: 0 }}>{webT("settings.memory.dreamReview.proposedAt", { time: proposalTime })}</span> : null}
    </section>
  );
}
