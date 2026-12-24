import { cardProjectLabel } from "@goat2/contracts-rs";
import { localizeHostError } from "../i18n/hostErrors";
// Settings › Archived threads (P5-T; owner 2026-11-30): v1's ArchivedThreadsPanel
// (components/settings/ArchivedThreadsPanel.tsx at 916b5ccc1b2): the archived threads grouped by project, newest archive
// first (:120-127), each with Unarchive (archive_thread {archived: false}) and confirmed Delete (delete_thread). The
// list is the cards with archivedAt. The host leaves most of them out of the card feed, so the page reads them while it is
// open (sidebar/archivedThreads.ts).
// Also mounts the 7-day "Recently deleted" restore list (Verdict #36, UX-P5-SAFETY-DOCK) backed by
// person-only list_delete_receipts / restore_deleted_thread / purge_delete_receipt commands.
import { useEffect, useRef, useState } from "react";
import type { ThreadCard, ThreadDeleteReceipt } from "../host/wire.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { ARCHIVED_PAGE_STEP, unseenArchived } from "@goat2/client";
import { useArchivedThreads } from "../sidebar/archivedThreads.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { useWebLocale, useWebT, webT as translateWeb } from "../i18n/index.ts";
import {
  notifyDeleteReceiptsChanged,
  showThreadDeletedUndoToast,
  subscribeDeleteReceiptsChanged,
  V1SoftDeletedThreadsShelf,
  type V1SoftDeletedThreadReceipt,
} from "../surfaces.ts";
import { getClientSettings } from "../hooks/useSettings";
import { formatFullTimestamp } from "../timestampFormat.ts";

const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";

const NEWEST_ARCHIVED = { sort: "archived_at" } as const;

function newestArchived(cards: Readonly<Record<string, ThreadCard>>): ThreadCard[] {
  return Object.values(cards)
    .filter((c) => c.kind !== "bot" && c.archivedAt !== null)
    .toSorted((a, b) => (b.archivedAt ?? "").localeCompare(a.archivedAt ?? "") || b.id.localeCompare(a.id));
}

/** Archived thread cards (bots excluded, as the thread list excludes them), grouped by project, newest archive first.
 * A group is keyed by the project id, or by the thread's full folder when it has none (two folders with one name stay
 * apart); its label is the host project's title (v1 shows project.title), else the checkout name. */
export function archivedGroups(
  cards: Readonly<Record<string, ThreadCard>>,
  projectTitles: ReadonlyMap<string, string> = new Map(),
): Array<{ key: string; label: string; threads: ThreadCard[] }> {
  const groups = new Map<string, { key: string; label: string; threads: ThreadCard[] }>();
  for (const c of newestArchived(cards)) {
    const key = c.projectId !== null ? "project:" + c.projectId : "folder:" + c.engine.cwd;
    const label = cardProjectLabel(c, !c.machine && c.projectId ? projectTitles.get(c.projectId) : null) ?? "";
    const group = groups.get(key) ?? { key, label, threads: [] };
    group.threads.push(c);
    groups.set(key, group);
  }
  return [...groups.values()];
}

export function ArchivedThreadsMain(props: { readonly onDeleted?: (threadId: string) => void } = {}) {
  const client = useClient();
  const locale = useWebLocale();
  const webT = useWebT();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const hostConnected = useHostSelector((s) => s.connection === undefined || s.connection === "open", Object.is);
  const { projects } = useHostProjects();
  const [error, setError] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingIds, setDeletingIds] = useState<ReadonlySet<string>>(() => new Set());

  // Recently deleted (7-day soft-delete recovery receipts).
  const [deleteReceipts, setDeleteReceipts] = useState<ReadonlyArray<ThreadDeleteReceipt>>([]);
  const [loadingDeleted, setLoadingDeleted] = useState(true);
  const [deletedError, setDeletedError] = useState<string | null>(null);
  const [pendingReceipt, setPendingReceipt] = useState<{
    readonly receiptId: string;
    readonly action: "restore" | "delete";
  } | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const loadSeqRef = useRef(0);
  const hasLoadedRef = useRef(false);
  const prevClientRef = useRef(client);

  // ratchet-allow react-effect-hooks -- fetch and subscribe to soft-delete recovery receipts on mount, host swap, and reconnect
  useEffect(() => {
    if (prevClientRef.current !== client) {
      prevClientRef.current = client;
      hasLoadedRef.current = false;
      setDeleteReceipts([]);
      setDeletedError(null);
    }
    if (!hostConnected) {
      setLoadingDeleted(false);
      if (!hasLoadedRef.current) {
        setDeletedError(
          translateWeb("settings.archived.errorLoadDeleted", {
            reason: translateWeb("app.hostRefused"),
          }),
        );
      }
      return;
    }
    let active = true;
    const loadReceipts = () => {
      const seq = ++loadSeqRef.current;
      if (!hasLoadedRef.current) setLoadingDeleted(true);
      setDeletedError(null);
      void client.command({ type: "list_delete_receipts" }).then(
        (r) => {
          if (!active || seq !== loadSeqRef.current) return;
          hasLoadedRef.current = true;
          setLoadingDeleted(false);
          if (!r.ok) {
            setDeletedError(
              translateWeb("settings.archived.errorLoadDeleted", {
                reason: (r.error?.message ? localizeHostError(r.error.message) : null) ?? translateWeb("settings.archived.errorGeneric"),
              }),
            );
            return;
          }
          setDeleteReceipts(r.value?.deleteReceipts ?? []);
        },
        () => {
          if (!active || seq !== loadSeqRef.current) return;
          hasLoadedRef.current = true;
          setLoadingDeleted(false);
          setDeletedError(
            translateWeb("settings.archived.errorLoadDeleted", {
              reason: translateWeb("settings.archived.errorGeneric"),
            }),
          );
        },
      );
    };
    loadReceipts();
    const unsubscribe = subscribeDeleteReceiptsChanged(loadReceipts);
    return () => {
      active = false;
      loadSeqRef.current += 1;
      unsubscribe();
    };
  }, [client, hostConnected, refreshTick]);

  const projectTitleMap = new Map(projects.map((p) => [p.id as string, p.title]));
  const groups = archivedGroups(cards, projectTitleMap);
  const pages = useArchivedThreads(client, NEWEST_ARCHIVED);
  const unseen = unseenArchived(pages.state, newestArchived(cards));
  const shelfReceipts: V1SoftDeletedThreadReceipt[] = deleteReceipts.map((r) => ({
    receiptId: r.receiptId,
    threadId: r.threadId,
    title: r.title ?? null,
    projectId: r.projectId ?? null,
    projectName: r.projectId ? projectTitleMap.get(r.projectId) ?? null : null,
    branch: r.branch ?? null,
    deletedAt: r.deletedAt,
    expiresAt: r.expiresAt,
    restoredAt: r.restoredAt ?? null,
  }));

  const removeDeletingId = (threadId: string) => {
    setDeletingIds((current) => {
      if (!current.has(threadId)) return current;
      const next = new Set(current);
      next.delete(threadId);
      return next;
    });
  };
  // A row is its card (threadKey: a thread on another machine keeps its machine, so a same-id local thread is never the
  // one unarchived or deleted); the command names that machine (host_status.remoteDeleteArchive forwarding).
  const unarchive = (card: ThreadCard) => {
    const threadId = threadKey(card.id, card.machine);
    if (deletingIds.has(threadId)) return;
    if (confirmDeleteId === threadId) setConfirmDeleteId(null);
    setError(null);
    // v1 :217-222: a failure says so; the row stays until the host's card change takes it out.
    void client.command({ type: "archive_thread", threadId: card.id, archived: false, ...(card.machine ? { machine: card.machine } : {}) }).then((r) => {
      if (!r.ok) {
        setError(webT("settings.archived.errorUnarchive", {
          reason: (r.error?.message ? localizeHostError(r.error.message) : null) ?? webT("settings.archived.errorGeneric"),
        }));
      }
    });
  };
  // "Delete permanently" only when this host said it deletes for good (host_status.softDeleteReceipts false), as the
  // delete dialogs do; a thread of another machine follows that machine's own setting, which this host does not know.
  const softDeleteReceipts = useHostStatusFlag(client, (c) => c.softDeleteReceipts());
  const deleteIsPermanent = (card: ThreadCard) => !card.machine && softDeleteReceipts === false;
  const confirmDelete = (card: ThreadCard) => {
    const threadId = threadKey(card.id, card.machine);
    const title = card.title;
    if (deletingIds.has(threadId)) return;
    setError(null);
    setDeletingIds((current) => {
      const next = new Set(current);
      next.add(threadId);
      return next;
    });
    void client.command({ type: "delete_thread", threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) }).then((r) => {
      removeDeletingId(threadId);
      if (!r.ok) {
        setError(webT("settings.archived.errorDelete", {
          reason: (r.error?.message ? localizeHostError(r.error.message) : null) ?? webT("settings.archived.errorGeneric"),
        }));
      } else {
        setConfirmDeleteId((current) => (current === threadId ? null : current));
        props.onDeleted?.(threadId);
        if (r.value?.deleteReceipt) {
          showThreadDeletedUndoToast({
            client,
            receipt: r.value.deleteReceipt,
            title,
          });
        }
        notifyDeleteReceiptsChanged();
      }
    }).catch(() => {
      removeDeletingId(threadId);
      setError(webT("settings.archived.errorDelete", {
        reason: webT("settings.archived.errorGeneric"),
      }));
    });
  };

  const restoreDeleted = (receiptId: string) => {
    if (pendingReceipt !== null) return;
    setDeletedError(null);
    setPendingReceipt({ receiptId, action: "restore" });
    void client.command({ type: "restore_deleted_thread", receiptId }).then(
      (r) => {
        setPendingReceipt(null);
        if (!r.ok) {
          setDeletedError(
            webT("settings.archived.errorRestoreDeleted", {
              reason: (r.error?.message ? localizeHostError(r.error.message) : null) ?? webT("settings.archived.errorGeneric"),
            }),
          );
          return;
        }
        loadSeqRef.current += 1;
        setDeleteReceipts((prev) => prev.filter((item) => item.receiptId !== receiptId));
        notifyDeleteReceiptsChanged();
      },
      () => {
        setPendingReceipt(null);
        setDeletedError(
          webT("settings.archived.errorRestoreDeleted", {
            reason: webT("settings.archived.errorGeneric"),
          }),
        );
      },
    );
  };

  const purgeDeleted = (receiptId: string) => {
    if (pendingReceipt !== null) return;
    setDeletedError(null);
    setPendingReceipt({ receiptId, action: "delete" });
    void client.command({ type: "purge_delete_receipt", receiptId }).then(
      (r) => {
        setPendingReceipt(null);
        if (!r.ok) {
          setDeletedError(
            webT("settings.archived.errorPurgeDeleted", {
              reason: (r.error?.message ? localizeHostError(r.error.message) : null) ?? webT("settings.archived.errorGeneric"),
            }),
          );
          return;
        }
        loadSeqRef.current += 1;
        setDeleteReceipts((prev) => prev.filter((item) => item.receiptId !== receiptId));
        notifyDeleteReceiptsChanged();
      },
      () => {
        setPendingReceipt(null);
        setDeletedError(
          webT("settings.archived.errorPurgeDeleted", {
            reason: webT("settings.archived.errorGeneric"),
          }),
        );
      },
    );
  };

  return (
    <div data-settings-page="archived" style={{ display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 16, maxWidth: 720, paddingBlock: 28, paddingInline: 28, width: "100%", boxSizing: "border-box" }}>
        <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{webT("settings.archived.title")}</h1>
        {error && <div role="alert" style={text(13, DANGER)}>{error}</div>}
        {groups.length === 0 && unseen === 0 && !pages.state.loading && !pages.state.failed ? (
          <div data-archived-empty="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={text(13, INK, 500)}>{webT("settings.archived.emptyTitle")}</div>
            <div style={text(12, MUTED)}>{webT("settings.archived.emptyDescription")}</div>
          </div>
        ) : groups.map(({ key, label, threads }) => {
          const groupLabel = label || webT("settings.archived.noProject");
          return (
            <section key={key} aria-label={groupLabel} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <h2 style={{ margin: 0, ...text(12, FAINT, 500) }}>{groupLabel}</h2>
              {threads.map((c) => {
                const rowKey = threadKey(c.id, c.machine);
                const isConfirming = confirmDeleteId === rowKey;
                const isDeleting = deletingIds.has(rowKey);
                const archivedAt = c.archivedAt
                  ? formatFullTimestamp(c.archivedAt, getClientSettings().timestampFormat, locale)
                  : "";
                return (
                  <div key={rowKey} data-archived-thread={c.id} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 12, paddingBlock: 8 }}>
                    <div style={{ display: "flex", flex: 1, flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <div style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{c.title}</div>
                      <div style={text(12, MUTED)}>{webT("settings.archived.archivedAt", { time: archivedAt })}</div>
                    </div>
                    <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 6 }}>
                      <button type="button" disabled={isDeleting} onClick={() => unarchive(c)} aria-label={webT("settings.archived.unarchiveAria", { title: c.title })}
                        style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: "var(--radius-mark)", background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
                        {webT("settings.archived.unarchive")}
                      </button>
                      {isConfirming ? (
                        <>
                          <button type="button" disabled={isDeleting} onClick={() => confirmDelete(c)} aria-label={webT("settings.archived.confirmDeleteAria", { title: c.title })}
                            style={{ border: `1px solid ${DANGER}`, borderRadius: "var(--radius-mark)", background: DANGER, cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, PRIMARY_INK, 500) }}>
                            {isDeleting
                              ? webT("settings.archived.deleting")
                              : webT(deleteIsPermanent(c) ? "settings.archived.deletePermanently" : "settings.archived.delete")}
                          </button>
                          <button type="button" disabled={isDeleting} onClick={() => setConfirmDeleteId(null)} aria-label={webT("settings.archived.cancelDeleteAria", { title: c.title })}
                            style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: "var(--radius-mark)", background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
                            {webT("settings.archived.cancel")}
                          </button>
                        </>
                      ) : (
                        <button type="button" disabled={isDeleting} onClick={() => { setError(null); setConfirmDeleteId(rowKey); }} aria-label={webT("settings.archived.deleteAria", { title: c.title })}
                          style={{ border: `1px solid ${DANGER_BORDER}`, borderRadius: "var(--radius-mark)", background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, DANGER, 500) }}>
                          {webT("settings.archived.delete")}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </section>
          );
        })}
        {pages.state.loading || pages.state.failed || unseen > 0 ? (
          <button type="button" data-archived-more="" disabled={pages.state.loading} aria-busy={pages.state.loading || undefined} onClick={pages.more}
            style={{ alignSelf: "flex-start", border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: "var(--radius-control)", background: "var(--goat2-surface, #FFFFFF)", cursor: pages.state.loading ? "default" : "pointer", opacity: pages.state.loading ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
            {pages.state.loading ? webT("sidebar.projects.loading") : pages.state.failed ? webT("sidebar.projects.retry")
              : webT("sidebar.list.showMore", { count: Math.min(unseen, ARCHIVED_PAGE_STEP) })}
          </button>
        ) : null}

        <V1SoftDeletedThreadsShelf
          receipts={shelfReceipts}
          loading={loadingDeleted}
          pendingReceiptId={pendingReceipt?.receiptId ?? null}
          pendingAction={pendingReceipt?.action ?? null}
          error={deletedError}
          onRetry={() => setRefreshTick((tick) => tick + 1)}
          onDismissError={() => setDeletedError(null)}
          onRestore={restoreDeleted}
          onDeletePermanently={purgeDeleted}
        />
      </div>
    </div>
  );
}
