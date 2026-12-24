import { HostErrorText } from "../i18n/HostErrorText";
// Collapsible 7-day soft-deleted threads restore list for Settings › Archived threads (Verdict #36).
// Matches the host ThreadDeleteReceipt wire contract, computes retention countdowns cleanly,
// and protects permanent deletion with a keyboard-accessible two-step confirmation.
import { useId, useRef, useState, type CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";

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

/** Soft-delete recovery receipt matching host wire ThreadDeleteReceipt + optional display projectName. */
export interface SoftDeletedThreadReceipt {
  readonly receiptId: string;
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
  /** Receipt ID currently undergoing restore or permanent deletion. */
  readonly pendingReceiptId?: string | null | undefined;
  /** Which operation is in flight for `pendingReceiptId`. */
  readonly pendingAction?: "restore" | "delete" | null | undefined;
  /** Optional error banner message from the last fetch, restore, or delete attempt. */
  readonly error?: string | null | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onDismissError?: (() => void) | undefined;
  readonly onRestore: (receiptId: string) => void;
  readonly onDeletePermanently: (receiptId: string) => void;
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

const FOCUS_RING_CLASS =
  "transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#0169CC)]";

export function SoftDeletedThreadsShelf(props: SoftDeletedThreadsShelfProps) {
  const {
    receipts,
    nowMs,
    defaultExpanded = true,
    loading = false,
    pendingReceiptId = null,
    pendingAction = null,
    error = null,
    onRetry,
    onDismissError,
    onRestore,
    onDeletePermanently,
  } = props;
  const webT = useWebT();
  const panelId = useId();
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [confirmingReceiptId, setConfirmingReceiptId] = useState<string | null>(null);
  const deleteButtonRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const cancelConfirmRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  const activeReceipts = receipts.filter((receipt) => !receipt.restoredAt);
  const effectiveNow = nowMs ?? Date.now();

  const openConfirm = (receiptId: string) => {
    setConfirmingReceiptId(receiptId);
    queueMicrotask(() => {
      cancelConfirmRefs.current.get(receiptId)?.focus();
    });
  };

  const closeConfirm = (receiptId: string) => {
    setConfirmingReceiptId(null);
    queueMicrotask(() => {
      deleteButtonRefs.current.get(receiptId)?.focus();
    });
  };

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
        gap: 8,
        paddingTop: 12,
        width: "100%",
      }}
    >
      <button
        type="button"
        data-soft-deleted-toggle=""
        aria-expanded={expanded}
        aria-controls={panelId}
        onClick={() => setExpanded((open) => !open)}
        className={FOCUS_RING_CLASS}
        style={{
          alignItems: "center",
          backgroundColor: "transparent",
          border: "none",
          borderRadius: "var(--radius-mark)",
          boxSizing: "border-box",
          cursor: "pointer",
          display: "flex",
          gap: 6,
          justifyContent: "space-between",
          paddingBlock: 6,
          paddingInline: 6,
          width: "100%",
        }}
      >
        <span style={{ alignItems: "center", display: "inline-flex", gap: 6, minWidth: 0 }}>
          <Chevron expanded={expanded} />
          <span style={textStyle(13, 18, INK, 600)}>{webT("sidebar.deleted.heading")}</span>
        </span>
        <span
          data-soft-deleted-count=""
          aria-label={webT("sidebar.deleted.countAria", { count: activeReceipts.length })}
          style={{
            ...textStyle(12, 16, MUTED, 500),
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 999,
            fontVariantNumeric: "tabular-nums",
            paddingBlock: 1,
            paddingInline: 8,
          }}
        >
          {activeReceipts.length}
        </span>
      </button>

      {expanded ? (
        <div id={panelId} data-soft-deleted-panel="" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {error !== null && error.trim().length > 0 ? (
            <div
              role="alert"
              data-soft-deleted-error=""
              style={{
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
                display: "flex",
                flexWrap: "wrap",
                gap: 8,
                justifyContent: "space-between",
                paddingBlock: 8,
                paddingInline: 10,
                ...textStyle(12, 16, DANGER_TEXT),
              }}
            >
              <span style={{ alignItems: "center", display: "inline-flex", gap: 6, minWidth: 0 }}>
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
                <span><HostErrorText message={error} /></span>
              </span>
              {onRetry || onDismissError ? (
                <span style={{ alignItems: "center", display: "inline-flex", gap: 6, flexShrink: 0 }}>
                  {onRetry ? (
                    <button
                      type="button"
                      data-soft-deleted-retry=""
                      onClick={onRetry}
                      className={FOCUS_RING_CLASS}
                      style={{
                        alignItems: "center",
                        backgroundColor: "var(--goat2-surface, #FFFFFF)",
                        border: "none",
                        borderRadius: "var(--radius-mark)",
                        boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                        boxSizing: "border-box",
                        cursor: "pointer",
                        display: "inline-flex",
                        height: 24,
                        paddingInline: 8,
                        ...textStyle(12, 16, INK, 500),
                      }}
                    >
                      {webT("sidebar.deleted.retry")}
                    </button>
                  ) : null}
                  {onDismissError ? (
                    <button
                      type="button"
                      data-soft-deleted-dismiss-error=""
                      onClick={onDismissError}
                      className={FOCUS_RING_CLASS}
                      style={{
                        alignItems: "center",
                        backgroundColor: "transparent",
                        border: "none",
                        borderRadius: "var(--radius-mark)",
                        boxSizing: "border-box",
                        cursor: "pointer",
                        display: "inline-flex",
                        height: 24,
                        paddingInline: 8,
                        ...textStyle(12, 16, MUTED, 500),
                      }}
                    >
                      {webT("sidebar.deleted.dismiss")}
                    </button>
                  ) : null}
                </span>
              ) : null}
            </div>
          ) : null}

          {loading ? (
            <div
              role="status"
              data-soft-deleted-loading=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                paddingBlock: 12,
                paddingInline: 12,
                ...textStyle(12, 16, MUTED),
              }}
            >
              {webT("sidebar.deleted.loading")}
            </div>
          ) : activeReceipts.length === 0 ? (
            <div
              data-soft-deleted-empty=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                borderRadius: "calc(var(--radius-control) - 2px)",
                boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                display: "flex",
                flexDirection: "column",
                gap: 2,
                paddingBlock: 10,
                paddingInline: 12,
              }}
            >
              <div style={textStyle(13, 18, INK, 500)}>{webT("sidebar.deleted.emptyTitle")}</div>
              <div style={textStyle(12, 16, MUTED)}>{webT("sidebar.deleted.emptyDescription")}</div>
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
                const isBusy = pendingReceiptId === receipt.receiptId;
                const isDeleting = isBusy && pendingAction === "delete";
                const isRestoring = isBusy && !isDeleting;
                const isConfirming = confirmingReceiptId === receipt.receiptId;
                const subtitleParts = [receipt.projectName?.trim(), retentionText].filter(
                  (part): part is string => part !== null && part !== undefined && part.length > 0,
                );

                return (
                  <li
                    key={receipt.receiptId}
                    data-soft-deleted-item={receipt.receiptId}
                    data-soft-deleted-thread={receipt.threadId}
                    aria-busy={isBusy || undefined}
                    style={{
                      alignItems: "center",
                      backgroundColor: "var(--goat2-surface, #FFFFFF)",
                      borderRadius: "calc(var(--radius-control) - 2px)",
                      boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                      boxSizing: "border-box",
                      display: "flex",
                      flexWrap: "wrap",
                      gap: 10,
                      justifyContent: "space-between",
                      opacity: isBusy ? 0.65 : 1,
                      paddingBlock: 8,
                      paddingInline: 12,
                    }}
                  >
                    <div style={{ display: "flex", flex: "1 1 180px", flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <div
                        style={{
                          ...textStyle(13, 18, INK, 500),
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {displayTitle}
                      </div>
                      {subtitleParts.length > 0 ? (
                        <div
                          data-soft-deleted-retention={receipt.receiptId}
                          style={{
                            ...textStyle(12, 16, isExpired ? DANGER_TEXT : MUTED),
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
                        data-soft-deleted-confirm={receipt.receiptId}
                        onKeyDown={(event) => {
                          if (event.key === "Escape") {
                            event.preventDefault();
                            closeConfirm(receipt.receiptId);
                          }
                        }}
                        style={{
                          alignItems: "center",
                          display: "inline-flex",
                          flexWrap: "wrap",
                          gap: 6,
                        }}
                      >
                        <span style={textStyle(12, 16, DANGER_TEXT, 500)}>
                          {webT("sidebar.deleted.confirmPrompt")}
                        </span>
                        <button
                          ref={(node) => {
                            if (node) cancelConfirmRefs.current.set(receipt.receiptId, node);
                            else cancelConfirmRefs.current.delete(receipt.receiptId);
                          }}
                          type="button"
                          data-soft-deleted-cancel-delete={receipt.receiptId}
                          disabled={isBusy}
                          aria-label={webT("sidebar.deleted.cancelDeleteAria", { title: displayTitle })}
                          onClick={() => closeConfirm(receipt.receiptId)}
                          className={FOCUS_RING_CLASS}
                          style={{
                            alignItems: "center",
                            backgroundColor: "var(--goat2-surface, #FFFFFF)",
                            border: "none",
                            borderRadius: "var(--radius-mark)",
                            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy ? "default" : "pointer",
                            display: "inline-flex",
                            height: 28,
                            paddingInline: 10,
                            ...textStyle(12, 16, MUTED, 500),
                          }}
                        >
                          {webT("sidebar.deleted.cancel")}
                        </button>
                        <button
                          type="button"
                          data-soft-deleted-confirm-delete={receipt.receiptId}
                          disabled={isBusy}
                          aria-label={webT("sidebar.deleted.confirmDeleteAria", { title: displayTitle })}
                          onClick={() => {
                            setConfirmingReceiptId(null);
                            onDeletePermanently(receipt.receiptId);
                          }}
                          className={FOCUS_RING_CLASS}
                          style={{
                            alignItems: "center",
                            backgroundColor: "var(--goat2-surface, #FFFFFF)",
                            border: "none",
                            borderRadius: "var(--radius-mark)",
                            boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy ? "default" : "pointer",
                            display: "inline-flex",
                            height: 28,
                            paddingInline: 10,
                            ...textStyle(12, 16, DANGER_TEXT, 600),
                          }}
                        >
                          {webT("sidebar.deleted.confirmDelete")}
                        </button>
                      </div>
                    ) : (
                      <div style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, gap: 6 }}>
                        <button
                          type="button"
                          data-soft-deleted-restore={receipt.receiptId}
                          disabled={isBusy || isExpired}
                          aria-label={webT("sidebar.deleted.restoreAria", { title: displayTitle })}
                          onClick={() => onRestore(receipt.receiptId)}
                          className={FOCUS_RING_CLASS}
                          style={{
                            alignItems: "center",
                            backgroundColor: "var(--goat2-surface, #FFFFFF)",
                            border: "none",
                            borderRadius: "var(--radius-mark)",
                            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy || isExpired ? "default" : "pointer",
                            display: "inline-flex",
                            height: 28,
                            opacity: isBusy || isExpired ? 0.5 : 1,
                            paddingInline: 10,
                            ...textStyle(12, 16, INK, 500),
                          }}
                        >
                          {isRestoring
                            ? webT("sidebar.deleted.restoring")
                            : webT("sidebar.deleted.restore")}
                        </button>
                        <button
                          ref={(node) => {
                            if (node) deleteButtonRefs.current.set(receipt.receiptId, node);
                            else deleteButtonRefs.current.delete(receipt.receiptId);
                          }}
                          type="button"
                          data-soft-deleted-delete={receipt.receiptId}
                          disabled={isBusy}
                          aria-label={webT("sidebar.deleted.deleteAria", { title: displayTitle })}
                          onClick={() => openConfirm(receipt.receiptId)}
                          className={FOCUS_RING_CLASS}
                          style={{
                            alignItems: "center",
                            backgroundColor: "transparent",
                            border: "none",
                            borderRadius: "var(--radius-mark)",
                            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
                            boxSizing: "border-box",
                            cursor: isBusy ? "default" : "pointer",
                            display: "inline-flex",
                            height: 28,
                            opacity: isBusy ? 0.5 : 1,
                            paddingInline: 10,
                            ...textStyle(12, 16, MUTED, 500),
                          }}
                        >
                          {isDeleting
                            ? webT("sidebar.deleted.deleting")
                            : webT("sidebar.deleted.delete")}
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
