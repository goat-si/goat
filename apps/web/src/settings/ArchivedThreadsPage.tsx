// Settings › Archived threads (P5-T; owner 2026-11-30: archive needs its way back): v1's ArchivedThreadsPanel
// (components/settings/ArchivedThreadsPanel.tsx at 916b5ccc1b2): the archived threads grouped by project, newest archive
// first (:120-127), each with Unarchive (:227-262), which sends archive_thread {archived: false}. The host keeps archived
// cards in the card feed, so the list is the cards with archivedAt. v1's row context menu (Unarchive, Delete) and its
// "Created" time are not here: delete comes with P5-T's delete slice and the card has no creation time.
import { useState } from "react";
import type { ThreadCard } from "../host/wire.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";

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

export function ArchivedThreadsMain() {
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const { projects } = useHostProjects();
  const [error, setError] = useState<string | null>(null);
  const groups = archivedGroups(cards, new Map(projects.map((p) => [p.id as string, p.title])));
  const unarchive = (threadId: string) => {
    setError(null);
    // v1 :217-222: a failure says so; the row stays until the host's card change takes it out.
    void client.command({ type: "archive_thread", threadId, archived: false }).then((r) => {
      if (!r.ok) setError("Failed to unarchive thread: " + (r.error?.message ?? "An error occurred."));
    });
  };
  return (
    <div data-settings-page="archived" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 16, maxWidth: 720, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
        <h1 style={{ margin: 0, ...text(20, INK, 600) }}>Archived threads</h1>
        {error && <div role="alert" style={text(13, MUTED)}>{error}</div>}
        {groups.length === 0 ? (
          <div data-archived-empty="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={text(13, INK, 500)}>No archived threads</div>
            <div style={text(12, MUTED)}>Archived threads will appear here.</div>
          </div>
        ) : groups.map(({ key, label, threads }) => (
          <section key={key} aria-label={label || "No project"} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h2 style={{ margin: 0, ...text(12, FAINT, 500) }}>{label || "No project"}</h2>
            {threads.map((c) => (
              <div key={c.id} data-archived-thread={c.id} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 12, paddingBlock: 8 }}>
                <div style={{ display: "flex", flex: 1, flexDirection: "column", gap: 2, minWidth: 0 }}>
                  <div style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{c.title}</div>
                  <div style={text(12, MUTED)}>Archived {new Date(c.archivedAt!).toLocaleString()}</div>
                </div>
                <button type="button" onClick={() => unarchive(c.id)} aria-label={`Unarchive ${c.title}`}
                  style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, background: "var(--goat2-surface, #FFFFFF)", cursor: "pointer", flexShrink: 0, paddingBlock: 4, paddingInline: 10, ...text(12, INK, 500) }}>
                  Unarchive
                </button>
              </div>
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}
