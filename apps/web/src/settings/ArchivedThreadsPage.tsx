// Settings › Archived threads (P5-T; owner 2026-11-30): v1's ArchivedThreadsPanel
// (components/settings/ArchivedThreadsPanel.tsx at 916b5ccc1b2): the archived threads grouped by project, newest archive
// first (:120-127), each with Unarchive (archive_thread {archived: false}) and confirmed Delete (delete_thread). The
// host keeps archived cards in the card feed, so the list is the cards with archivedAt.
import { useState } from "react";
import type { ThreadCard } from "../host/wire.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";

const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";

/** Archived thread cards (bots excluded, as the thread list excludes them), grouped by project, newest archive first.
 * A group is keyed by the project id, or by the thread's full folder when it has none (two folders with one name stay
 * apart); its label is the host project's title (v1 shows project.title), else the id, else the folder's name. */
export function archivedGroups(
  cards: Readonly<Record<string, ThreadCard>>,
  projectTitles: ReadonlyMap<string, string> = new Map(),
): Array<{ key: string; label: string; threads: ThreadCard[] }> {
  const groups = new Map<string, { key: string; label: string; threads: ThreadCard[] }>();
  const archived = Object.values(cards)
    .filter((c) => c.kind !== "bot" && c.archivedAt !== null)
    .toSorted((a, b) => b.archivedAt!.localeCompare(a.archivedAt!) || b.id.localeCompare(a.id));
  for (const c of archived) {
    const key = c.projectId !== null ? "project:" + c.projectId : "folder:" + c.engine.cwd;
    const label = c.projectId !== null
      ? projectTitles.get(c.projectId) ?? c.projectId
      : c.engine.cwd.split("/").filter(Boolean).at(-1) ?? c.engine.cwd;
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
  const { projects } = useHostProjects();
  const [error, setError] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingIds, setDeletingIds] = useState<ReadonlySet<string>>(() => new Set());
  const groups = archivedGroups(cards, new Map(projects.map((p) => [p.id as string, p.title])));
  const removeDeletingId = (threadId: string) => {
    setDeletingIds((current) => {
      if (!current.has(threadId)) return current;
      const next = new Set(current);
      next.delete(threadId);
      return next;
    });
  };
  const unarchive = (threadId: string) => {
    if (deletingIds.has(threadId)) return;
    if (confirmDeleteId === threadId) setConfirmDeleteId(null);
    setError(null);
    // v1 :217-222: a failure says so; the row stays until the host's card change takes it out.
    void client.command({ type: "archive_thread", threadId, archived: false }).then((r) => {
      if (!r.ok) {
        setError(webT("settings.archived.errorUnarchive", {
          reason: r.error?.message ?? webT("settings.archived.errorGeneric"),
        }));
      }
    });
  };
  const confirmDelete = (threadId: string) => {
    if (deletingIds.has(threadId)) return;
    setError(null);
    setDeletingIds((current) => {
      const next = new Set(current);
      next.add(threadId);
      return next;
    });
    void client.command({ type: "delete_thread", threadId }).then((r) => {
      removeDeletingId(threadId);
      if (!r.ok) {
        setError(webT("settings.archived.errorDelete", {
          reason: r.error?.message ?? webT("settings.archived.errorGeneric"),
        }));
      } else {
        setConfirmDeleteId((current) => (current === threadId ? null : current));
        props.onDeleted?.(threadId);
      }
    }).catch(() => {
      removeDeletingId(threadId);
      setError(webT("settings.archived.errorDelete", {
        reason: webT("settings.archived.errorGeneric"),
      }));
    });
  };
  return (
    <div data-settings-page="archived" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 16, maxWidth: 1180, paddingBlock: 28, paddingInline: 36, width: "100%", boxSizing: "border-box" }}>
        <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{webT("settings.archived.title")}</h1>
        {error && <div role="alert" style={text(13, DANGER)}>{error}</div>}
        {groups.length === 0 ? (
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
                const isConfirming = confirmDeleteId === c.id;
                const isDeleting = deletingIds.has(c.id);
                const archivedAt = c.archivedAt
                  ? new Date(c.archivedAt).toLocaleString(locale === "ko" ? "ko-KR" : undefined)
                  : "";
                return (
                  <div key={c.id} data-archived-thread={c.id} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 12, paddingBlock: 8 }}>
                    <div style={{ display: "flex", flex: 1, flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <div style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{c.title}</div>
                      <div style={text(12, MUTED)}>{webT("settings.archived.archivedAt", { time: archivedAt })}</div>
                    </div>
                    <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 6 }}>
                      <button type="button" disabled={isDeleting} onClick={() => unarchive(c.id)} aria-label={webT("settings.archived.unarchiveAria", { title: c.title })}
                        style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
                        {webT("settings.archived.unarchive")}
                      </button>
                      {isConfirming ? (
                        <>
                          <button type="button" disabled={isDeleting} onClick={() => confirmDelete(c.id)} aria-label={webT("settings.archived.confirmDeleteAria", { title: c.title })}
                            style={{ border: `1px solid ${DANGER}`, borderRadius: 6, background: DANGER, cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, PRIMARY_INK, 500) }}>
                            {isDeleting ? webT("settings.archived.deleting") : webT("settings.archived.deletePermanently")}
                          </button>
                          <button type="button" disabled={isDeleting} onClick={() => setConfirmDeleteId(null)} aria-label={webT("settings.archived.cancelDeleteAria", { title: c.title })}
                            style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
                            {webT("settings.archived.cancel")}
                          </button>
                        </>
                      ) : (
                        <button type="button" disabled={isDeleting} onClick={() => { setError(null); setConfirmDeleteId(c.id); }} aria-label={webT("settings.archived.deleteAria", { title: c.title })}
                          style={{ border: `1px solid ${DANGER_BORDER}`, borderRadius: 6, background: "var(--goat2-surface, #FFFFFF)", cursor: isDeleting ? "default" : "pointer", flexShrink: 0, opacity: isDeleting ? 0.6 : 1, paddingBlock: 4, paddingInline: 10, ...text(12, DANGER, 500) }}>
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
      </div>
    </div>
  );
}
