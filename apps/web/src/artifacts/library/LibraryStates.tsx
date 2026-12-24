// What the Artifacts page says when there is nothing to list, when a machine is missing, and after an archive.
import type { ReactNode } from "react";
import { EmptyState } from "../../components/ui/empty.tsx";
import { useWebT } from "../../i18n/index.ts";
import { ArtifactsIcon } from "../ArtifactIcons.tsx";
import type { ArtifactLibrary } from "./useArtifactLibrary.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { clearLibraryFilters, setLibraryState, type LibraryState } from "./libraryState.ts";

function useMachineName(): (machine: MachineRef | null) => string {
  const t = useWebT();
  return (machine) => (machine === null ? t("artifacts.list.thisMachine") : machine.name || machine.nodeId);
}

export function LibraryEmpty({ state }: { readonly state: LibraryState }) {
  const t = useWebT();
  const filtered = state.query !== "" || state.kind !== "" || state.purpose !== "" || state.project !== null || state.machine !== "";
  if (!filtered) {
    const everything = state.view === "all";
    return (
      <div className="library-empty" data-library-empty={state.view} role="status">
        <EmptyState icon={<ArtifactsIcon size={24} />} title={everything ? t("artifacts.list.empty") : t(`artifacts.library.empty.${state.view as "opened" | "starred" | "archived"}`)} description={t(everything ? "artifacts.well.body" : `artifacts.library.empty.${state.view as "opened" | "starred" | "archived"}Body`)} />
      </div>
    );
  }
  return (
    <div className="library-empty" data-library-empty="filtered" role="status">
      <EmptyState icon={<ArtifactsIcon size={24} />} title={state.query === "" ? t("artifacts.library.noMatch.filters") : t(state.in === "content" ? "artifacts.library.noMatch.content" : "artifacts.library.noMatch.query", { query: state.query })} description={t(state.view === "archived" ? "artifacts.library.noMatch.fewer" : "artifacts.library.noMatch.archived")}>
      <div className="library-empty-actions">
        <button type="button" className="library-button" data-library-clear="" onClick={clearLibraryFilters}>{t("artifacts.library.clear")}</button>
        {state.view === "archived" ? null : <button type="button" className="library-button" data-quiet="" onClick={() => setLibraryState({ view: "archived" })}>{t("artifacts.library.searchArchive")}</button>}
      </div>
      </EmptyState>
    </div>
  );
}

/** Machines missing from the list, and machines too old to browse in full. */
export function LibraryNotes({ library }: { readonly library: ArtifactLibrary }) {
  const { trouble, limited } = library;
  const t = useWebT();
  const name = useMachineName();
  const [first] = trouble;
  const limitedNames = limited.filter((machine) => !trouble.some((one) => one.machine === machine)).map(name);
  const names = (machines: readonly (MachineRef | null)[]) => machines.map(name).join(", ");
  return (
    <>
      {first ? (
        <div className="library-note" role="status" data-library-trouble="">
          <span>
            {trouble.length > 1 ? t("artifacts.library.trouble.many", { count: trouble.length }) + " (" + trouble.map((one) => name(one.machine)).join(", ") + ")" : first.machine === null && first.message ? first.message : t("artifacts.library.trouble.one", { machine: name(first.machine) })}
          </span>
          <button type="button" className="library-link" onClick={library.retry}>{t("artifacts.offline.retry")}</button>
        </div>
      ) : null}
      {limitedNames.length > 0 ? <div className="library-note" role="note" data-library-limited=""><span>{t("artifacts.library.limited", { machines: limitedNames.join(", ") })}</span></div> : null}
      {library.unsearched.length > 0 ? <div className="library-note" role="note" data-library-unsearched=""><span>{t("artifacts.library.unsearched", { machines: names(library.unsearched) })}</span></div> : null}
      {library.indexing.length > 0 ? (
        <div className="library-note" role="status" data-library-indexing="">
          <span>{t("artifacts.library.indexing", { machines: names(library.indexing) })}</span>
          <button type="button" className="library-link" onClick={library.searchAgain}>{t("artifacts.library.searchAgain")}</button>
        </div>
      ) : null}
    </>
  );
}

/** A bar over the list's lower edge: the selection's actions, or what was just done and how to undo it. */
export function LibraryBar({ label, children }: { readonly label: string; readonly children: ReactNode }) {
  return <div className="library-bar" role="group" aria-label={label}>{children}</div>;
}
