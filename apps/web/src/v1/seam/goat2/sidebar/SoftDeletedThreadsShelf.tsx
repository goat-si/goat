// Collapsible 7-day soft-deleted threads restore shelf for the sidebar.
// Matches the host ThreadDeleteReceipt shape, computes retention countdowns cleanly, and protects permanent deletion with a two-step confirmation.
import { useId, useState, type CSSProperties } from "react";
import { useWebT } from "../../../../i18n/index.ts";

const SANS = 'var(--font-sans, "SF Pro", system-ui, sans-serif)';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const DANGER = "var(--goat2-danger-strong, #DC2626)";
const DANGER_TEXT = "var(--goat2-danger-text, #b42318)";

const DAY_MS = 24 * 60 * 60 * 1000;

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: SANS,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

/** Soft-delete recovery receipt matching host ThreadDeleteReceipt (camelCase JSON). */
export interface SoftDeletedThreadReceipt {
  readonly receiptId?: string | undefined;
  readonly threadId: string;
  readonly title?: string | null | undefined;
  readonly projectName?: string | null | undefined;
  readonly projectId?: string | null | undefined;
  readonly branch?: string | null | undefined;
  readonly deletedAt: string;
  readonly expiresAt: string;
  readonly restoredAt?: string | null | undefined;
}

export interface RetentionRemaining {
  readonly status: "days" | "expiring_today" | "expired" | "unknown";
  readonly days: number | null;
}

/** Computes remaining retention time before permanent purge from an RFC 3339 `expiresAt` timestamp. */
export function computeRetentionRemaining(expiresAt: string, nowMs: number): RetentionRemaining {
  const expiresMs = Date.parse(expiresAt);
  if (!Number.isFinite(expiresMs) || !Number.isFinite(nowMs)) {
    return { status: "unknown", days: null };
  }
  const diffMs = expiresMs - nowMs;
  if (diffMs <= 0) {
    return { status: "expired", days: 0 };
  }
  if (diffMs < DAY_MS) {
    return { status: "expiring_today", days: 0 };
  }
  return { status: "days", days: Math.ceil(diffMs / DAY_MS) };
}

export interface SoftDeletedThreadsShelfProps {
  readonly receipts: ReadonlyArray<SoftDeletedThreadReceipt>;
  /** Optional clock override (epoch ms) for deterministic retention countdowns. */
  readonly nowMs?: number | undefined;
  /** Whether the collapsible shelf starts expanded (defaults to true). */
  readonly defaultExpanded?: boolean | undefined;
  /** True while initially fetching soft-deleted thread receipts. */
  readonly loading?: boolean | undefined;
  /** Thread ID currently undergoing restore or permanent deletion. */
  readonly pendingThreadId?: string | null | undefined;
  /** Optional error banner message from the last restore or delete attempt. */
  readonly error?: string | null | undefined;
  readonly onRestore: (threadId: string) => void;
  readonly onDeletePermanently: (threadId: string) => void;
}

function Chevron({ expanded }: { readonly expanded: boolean }) {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 16 16"
      aria-hidden
      style={{
        flexShrink: 0,
        transform: expanded ? "rotate(90deg)" : "rotate(0deg)",
        transition: "transform 120ms ease",
      }}
    >
      <path
        d="M6 3.5L10.5 8L6 12.5"
        fill="none"
        stroke={FAINT}
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function SoftDeletedThreadsShelf(props: SoftDeletedThreadsShelfProps) {
  const {
    receipts,
    nowMs,
    defaultExpanded = true,
    loading = false,
    pendingThreadId = null,
    error = null,
    onRestore,
    onDeletePermanently,
  } = props;
  const webT = useWebT();
  const panelId = useId();
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [confirmingThreadId, setConfirmingThreadId] = useState<string | null>(null);

  const activeReceipts = receipts.filter((receipt) => !receipt.restoredAt);
  const effectiveNow = nowMs ?? Date.now();

  const formatRetention = (remaining: RetentionRemaining): string | null => {
    if (remaining.status === "expired") return webT("sidebar.deleted.expired");
    if (remaining.status === "expiring_today") return webT("sidebar.deleted.expiringToday");
    if (remaining.status === "days" && remaining.days !== null) {
      return remaining.days === 1
        ? webT("sidebar.deleted.daysRemainingOne")
        : webT("sidebar.deleted.daysRemainingOther", { count: remaining.days });
    }
    return null;
  };

  return (
    <section
      data-soft-deleted-shelf=""
      aria-label={webT("sidebar.deleted.sectionAria")}
      style={{
        borderTop: "1px solid var(--goat2-border, #ECECEC)",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        gap: 6,
        paddingBlock: 8,
        paddingInline: 8,
        width: "100%",
      }}
    >
      <button
        type="button"
        data-soft-deleted-toggle=""
        aria-expanded={expanded}
        aria-controls={panelId}
        onClick={() => setExpanded((open) => !open)}
        className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
        style={{
          alignItems: "center",
          backgroundColor: "transparent",
          border: "none",
          borderRadius: 6,
          boxSizing: "border-box",
          cursor: "pointer",
          display: "flex",
          gap: 6,
          justifyContent: "space-between",
          paddingBlock: 5,
          paddingInline: 6,
          width: "100%",
        }}
      >
        <span style={{ alignItems: "center", display: "inline-flex", gap: 6, minWidth: 0 }}>
          <Chevron expanded={expanded} />
          <span style={textStyle(12, 16, MUTED, 600)}>{webT("sidebar.deleted.heading")}</span>
        </span>
        <span
          data-soft-deleted-count=""
          aria-label={webT("sidebar.deleted.countAria", { count: activeReceipts.length })}
          style={{
            ...textStyle(11, 15, FAINT, 500),
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 999,
            fontVariantNumeric: "tabular-nums",
            paddingBlock: 1,
            paddingInline: 6,
          }}
        >
          {activeReceipts.length}
        </span>
      </button>

      {expanded ? (
        <div id={panelId} data-soft-deleted-panel="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          {error !== null && error.trim().length > 0 ? (
            <div
              role="alert"
              data-soft-deleted-error=""
              style={{
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                borderRadius: 8,
                boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
                display: "flex",
                gap: 6,
                paddingBlock: 6,
                paddingInline: 8,
                ...textStyle(12, 16, DANGER_TEXT),
              }}
            >
              <span
                aria-hidden
                style={{
                  backgroundColor: DANGER,
                  borderRadius: 999,
                  flexShrink: 0,
                  height: 6,
                  width: 6,
                }}
              />
              <span>{error}</span>
            </div>
          ) : null}

          {loading ? (
            <div
              role="status"
              data-soft-deleted-loading=""
              style={{ paddingBlock: 10, paddingInline: 6, ...textStyle(12, 16, MUTED) }}
            >
              {webT("sidebar.deleted.loading")}
            </div>
          ) : activeReceipts.length === 0 ? (
            <div
              data-soft-deleted-empty=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                borderRadius: 8,
                boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                display: "flex",
                flexDirection: "column",
                gap: 2,
                paddingBlock: 10,
                paddingInline: 10,
              }}
            >
              <div style={textStyle(12, 16, INK, 500)}>{webT("sidebar.deleted.emptyTitle")}</div>
              <div style={textStyle(11, 15, MUTED)}>{webT("sidebar.deleted.emptyDescription")}</div>
            </div>
          ) : (
            <ul
              data-soft-deleted-list=""
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                listStyle: "none",
                margin: 0,
                padding: 0,
              }}
            >
              {activeReceipts.map((receipt) => {
                const displayTitle =
                  receipt.title !== null && receipt.title !== undefined && receipt.title.trim().length > 0
                    ? receipt.title.trim()
                    : webT("sidebar.deleted.untitled");
                const remaining = computeRetentionRemaining(receipt.expiresAt, effectiveNow);
                const retentionText = formatRetention(remaining);
                const isExpired = remaining.status === "expired";
                const isBusy = pendingThreadId === receipt.threadId;
                const isConfirming = confirmingThreadId === receipt.threadId;
                const subtitleParts = [receipt.projectName?.trim(), retentionText].filter(
                  (part): part is string => part !== null && part !== undefined && part.length > 0,
                );

                return (
                  <li
                    key={receipt.receiptId ?? receipt.threadId}
                    data-soft-deleted-item={receipt.threadId}
                    aria-busy={isBusy || undefined}
                    style={{
                      backgroundColor: "var(--goat2-surface, #FFFFFF)",
                      borderRadius: 8,
                      boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                      boxSizing: "border-box",
                      display: "flex",
                      flexDirection: "column",
                      gap: 6,
                      opacity: isBusy ? 0.65 : 1,
                      paddingBlock: 8,
                      paddingInline: 10,
                    }}
                  >
                    <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <div
                        style={{
                          ...textStyle(12, 16, INK, 500),
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {displayTitle}
                      </div>
                      {subtitleParts.length > 0 ? (
                        <div
                          data-soft-deleted-retention={receipt.threadId}
                          style={{
                            ...textStyle(11, 15, isExpired ? DANGER_TEXT : FAINT),
                            fontVariantNumeric: "tabular-nums",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {subtitleParts.join(" · ")}
                        </div>
                      ) : null}
                    </div>

                    {isConfirming ? (
                      <div
                        role="group"
                        data-soft-deleted-confirm={receipt.threadId}
                        onKeyDown={(event) => {
                          if (event.key === "Escape") {
                            event.preventDefault();
                            setConfirmingThreadId(null);
                          }
                        }}
                        style={{
                          alignItems: "center",
                          display: "flex",
                          flexWrap: "wrap",
                          gap: 6,
                          justifyContent: "space-between",
                        }}
                      >
                        <span style={textStyle(11, 15, DANGER_TEXT, 500)}>
                          {webT("sidebar.deleted.confirmPrompt")}
                        </span>
                        <div style={{ alignItems: "center", display: "inline-flex", gap: 6 }}>
                          <button
                            type="button"
                            data-soft-deleted-cancel-delete={receipt.threadId}
                            disabled={isBusy}
                            aria-label={webT("sidebar.deleted.cancelDeleteAria", { title: displayTitle })}
                            onClick={() => setConfirmingThreadId(null)}
                            className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
                            style={{
                              alignItems: "center",
                              backgroundColor: "var(--goat2-surface, #FFFFFF)",
                              border: "none",
                              borderRadius: 6,
                              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                              boxSizing: "border-box",
                              cursor: isBusy ? "default" : "pointer",
                              display: "inline-flex",
                              height: 24,
                              paddingInline: 8,
                              ...textStyle(11, 15, MUTED, 500),
                            }}
                          >
                            {webT("sidebar.deleted.cancel")}
                          </button>
                          <button
                            type="button"
                            data-soft-deleted-confirm-delete={receipt.threadId}
                            disabled={isBusy}
                            aria-label={webT("sidebar.deleted.confirmDeleteAria", { title: displayTitle })}
                            onClick={() => {
                              setConfirmingThreadId(null);
                              onDeletePermanently(receipt.threadId);
                            }}
                            className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
                            style={{
                              alignItems: "center",
                              backgroundColor: "var(--goat2-surface, #FFFFFF)",
                              border: "none",
                              borderRadius: 6,
                              boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
                              boxSizing: "border-box",
                              cursor: isBusy ? "default" : "pointer",
                              display: "inline-flex",
                              height: 24,
                              paddingInline: 8,
                              ...textStyle(11, 15, DANGER_TEXT, 600),
                            }}
                          >
                            {webT("sidebar.deleted.confirmDelete")}
                          </button>
                        </div>
                      </div>
                    ) : (
                      <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          data-soft-deleted-restore={receipt.threadId}
                          disabled={isBusy || isExpired}
                          aria-label={webT("sidebar.deleted.restoreAria", { title: displayTitle })}
                          onClick={() => onRestore(receipt.threadId)}
                          className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
                          style={{
                            alignItems: "center",
                            backgroundColor: "var(--goat2-surface, #FFFFFF)",
                            border: "none",
                            borderRadius: 6,
                            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy || isExpired ? "default" : "pointer",
                            display: "inline-flex",
                            height: 24,
                            opacity: isBusy || isExpired ? 0.5 : 1,
                            paddingInline: 8,
                            ...textStyle(11, 15, INK, 500),
                          }}
                        >
                          {isBusy
                            ? webT("sidebar.deleted.restoring")
                            : webT("sidebar.deleted.restore")}
                        </button>
                        <button
                          type="button"
                          data-soft-deleted-delete={receipt.threadId}
                          disabled={isBusy}
                          aria-label={webT("sidebar.deleted.deleteAria", { title: displayTitle })}
                          onClick={() => setConfirmingThreadId(receipt.threadId)}
                          className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
                          style={{
                            alignItems: "center",
                            backgroundColor: "transparent",
                            border: "none",
                            borderRadius: 6,
                            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy ? "default" : "pointer",
                            display: "inline-flex",
                            height: 24,
                            opacity: isBusy ? 0.5 : 1,
                            paddingInline: 8,
                            ...textStyle(11, 15, MUTED, 500),
                          }}
                        >
                          {webT("sidebar.deleted.delete")}
                        </button>
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      ) : null}
    </section>
  );
}
