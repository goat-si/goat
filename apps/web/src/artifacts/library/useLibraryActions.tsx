// What a person does to artifacts in the library: star, archive, delete, for one or for a selection, and undoing an archive.
import { useRef, useState, type ReactNode } from "react";
import type { HostClient } from "../../host/client.ts";
import { servesArtifactLibrary, type ArtifactLibraryView, type ArtifactsFeed } from "../../host/artifacts.ts";
import { useWebT } from "../../i18n/index.ts";
import { confirmDialog } from "../../surfaces.ts";
import { deleteArtifact, getArtifact, setArtifactArchived, setArtifactStarred, type ArtifactAnswer } from "../api.ts";
import { LibraryBar } from "./LibraryStates.tsx";
import type { LibraryRow } from "./libraryModel.ts";

const UNDO_MS = 8_000;
/** Commands of one action on their way at once. */
const AT_ONCE = 6;

export interface LibraryActions {
  readonly selecting: boolean;
  readonly setSelecting: (selecting: boolean) => void;
  readonly selected: ReadonlyMap<string, LibraryRow>;
  readonly select: (row: LibraryRow, selected: boolean) => void;
  readonly star: (rows: readonly LibraryRow[], starred: boolean) => Promise<void>;
  /** Archives, or restores in the archive. */
  readonly archive: (rows: readonly LibraryRow[]) => Promise<void>;
  /** The selection's bar, or what was just archived. */
  readonly bar: ReactNode;
}

function requestKey(): string {
  return "ui-artifact-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + String(Math.random()));
}

/** Runs the command for every row, a few at a time, and gives the answers in the rows' order. */
async function forEachRow<T>(rows: readonly LibraryRow[], run: (row: LibraryRow) => Promise<T>): Promise<readonly T[]> {
  const answers: T[] = [];
  for (let i = 0; i < rows.length; i += AT_ONCE) answers.push(...await Promise.all(rows.slice(i, i + AT_ONCE).map(run)));
  return answers;
}

export function useLibraryActions(client: HostClient, feed: ArtifactsFeed, view: ArtifactLibraryView, loaded: readonly LibraryRow[]): LibraryActions {
  const t = useWebT();
  const [selecting, setSelectingState] = useState(false);
  const [selected, setSelected] = useState<ReadonlyMap<string, LibraryRow>>(() => new Map());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [archived, setArchived] = useState<{ readonly rows: readonly LibraryRow[]; readonly to: boolean } | null>(null);
  const undoTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const confirming = useRef(false);
  // A search or a filter keeps the selection; another view has other actions, so it starts with none.
  const [shownView, setShownView] = useState(view);
  if (view !== shownView) {
    setShownView(view);
    setSelected(new Map());
  }

  const select = (row: LibraryRow, on: boolean) => setSelected((old) => {
    const next = new Map(old);
    if (on) next.set(row.key, row);
    else next.delete(row.key);
    return next;
  });
  const setSelecting = (on: boolean) => { setSelectingState(on); setError(null); if (!on) setSelected(new Map()); };
  const apply = async (rows: readonly LibraryRow[], run: (row: LibraryRow) => Promise<ArtifactAnswer<unknown>>) => {
    if (rows.length === 0) return [];
    setBusy(true);
    setError(null);
    const answers = await forEachRow(rows, run);
    const done = rows.filter((_, i) => answers[i]?.ok);
    const failures = [...new Set(answers.flatMap((answer) => (answer.ok ? [] : [answer.message])))];
    setSelected((old) => {
      const next = new Map(old);
      for (const row of done) next.delete(row.key);
      return next;
    });
    setError(failures.length > 0 ? failures.join("; ") : null);
    setBusy(false);
    return done;
  };
  const refOf = (row: LibraryRow) => ({ machine: row.machine, artifactId: row.artifact.artifactId });
  const star = async (rows: readonly LibraryRow[], starred: boolean) => {
    if (!busy) await apply(rows, (row) => setArtifactStarred(client, refOf(row), starred));
  };
  const say = (next: typeof archived) => {
    if (undoTimer.current !== null) clearTimeout(undoTimer.current);
    setArchived(next);
    undoTimer.current = next === null ? null : setTimeout(() => setArchived(null), UNDO_MS);
  };
  const canArchive = (row: LibraryRow) => servesArtifactLibrary(feed, row.machine);
  const archive = async (asked: readonly LibraryRow[]) => {
    const rows = asked.filter(canArchive);
    if (busy) return;
    const to = view !== "archived";
    const done = await apply(rows, (row) => setArtifactArchived(client, refOf(row), to));
    if (done.length === 0) return;
    if (selecting && done.length === asked.length) setSelecting(false);
    say({ rows: done, to });
  };
  const undo = async () => {
    if (archived === null || busy) return;
    say(null);
    await apply(archived.rows, (row) => setArtifactArchived(client, refOf(row), !archived.to));
  };
  const live = new Map((selecting ? loaded : []).map((row) => [row.key, row]));
  const remove = async (rows: readonly LibraryRow[]) => {
    if (busy || confirming.current || rows.length === 0) return;
    confirming.current = true;
    setBusy(true);
    // Another search may have hidden a selected row since: what is deleted is the version of now, before the question.
    const current = rows.every((row) => live.has(row.key)) ? rows : await forEachRow(rows, async (row) => {
      if (live.has(row.key)) return row;
      const answer = await getArtifact(client, refOf(row));
      return answer.ok ? { ...row, artifact: answer.value.artifact } : row;
    });
    const accepted = await confirmDialog(
      t("artifacts.bulk.confirm", { count: rows.length }) + "\n\n" + t("artifacts.actions.savedFilesRemain"),
      { variant: "destructive", initialFocus: "cancel" },
    ).finally(() => { confirming.current = false; setBusy(false); });
    if (accepted) await apply(current, (row) => deleteArtifact(client, refOf(row), row.artifact.latestVersion, requestKey()));
  };

  // As they are now: a row that changed since it was ticked has another version.
  const rows = [...selected.values()].map((row) => live.get(row.key) ?? row);
  const none = busy || rows.length === 0;
  let bar: ReactNode = null;
  if (selecting) {
    bar = (
      <LibraryBar label={t("artifacts.library.selection")}>
        <span data-library-selected="">{t("artifacts.library.selected", { count: rows.length })}</span>
        <button type="button" className="library-button" disabled={none} onClick={() => void star(rows, true)}>{t("artifacts.actions.star")}</button>
        <button type="button" className="library-button" data-artifacts-bulk-archive="" disabled={none || !rows.some(canArchive)} onClick={() => void archive(rows)}>{t(view === "archived" ? "artifacts.actions.unarchive" : "artifacts.actions.archive")}</button>
        <button type="button" className="library-button" data-artifacts-bulk-delete="" disabled={none} onClick={() => void remove(rows)}>{t("artifacts.actions.delete")}</button>
        {error ? <p role="alert">{error}</p> : null}
      </LibraryBar>
    );
  } else if (error) {
    bar = <LibraryBar label={t("artifacts.library.selection")}><p role="alert">{error}</p></LibraryBar>;
  } else if (archived) {
    bar = (
      <LibraryBar label={t("artifacts.library.selection")}>
        <span role="status" data-library-archived="">{t(archived.to ? "artifacts.library.archived" : "artifacts.library.restored", { count: archived.rows.length })}</span>
        <button type="button" className="library-button" data-library-undo="" disabled={busy} onClick={() => void undo()}>{t("artifacts.library.undo")}</button>
      </LibraryBar>
    );
  }
  return { selecting, setSelecting, selected, select, star, archive, bar };
}
