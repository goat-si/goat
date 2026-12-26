// The library's list with its heading and its states: loading, nothing there, nothing matches, a machine
// missing. The same list stands in the well while browsing and in the sidebar beside an open artifact.
import type { KeyboardEvent, ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { libraryFilterKey } from "../../host/artifacts.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import type { ItemsLayout } from "./itemsGeometry.ts";
import { LibraryItem } from "./LibraryItem.tsx";
import { kindName, purposeName } from "./libraryNames.ts";
import { hasLibraryGaps, LibraryEmpty, LibraryGaps } from "./LibraryStates.tsx";
import type { LibraryRow } from "./libraryModel.ts";
import { clearLibraryFilters, type LibraryState } from "./libraryState.ts";
import type { ArtifactLibrary } from "./useArtifactLibrary.ts";
import type { LibraryActions } from "./useLibraryActions.tsx";
import { VirtualItems, type ItemsPosition } from "./VirtualItems.tsx";

const SKELETONS = 12;

/** children: what stands beside the count. */
export function LibraryHead({ state, library, actions, children }: { readonly state: LibraryState; readonly library: ArtifactLibrary; readonly actions: LibraryActions; readonly children?: ReactNode }) {
  const t = useWebT();
  const locale = useWebLocale();
  const filters = [state.purpose && purposeName(state.purpose, t), state.kind && kindName(state.kind, t), state.project?.title].filter(Boolean);
  return (
    <div className="library-head">
      <h2>{filters.length > 0 ? filters.join(", ") : t(`artifacts.library.view.${state.view}`)}</h2>
      <span className="library-head-count" data-artifacts-count="" aria-live="polite">{library.counts?.total.toLocaleString(locale)}</span>
      {children}
      {filters.length > 0 || state.query !== "" || state.machine !== "" ? <button type="button" className="library-link" data-library-clear="" onClick={clearLibraryFilters}>{t("artifacts.library.clear")}</button> : null}
      {library.rows.length > 0 || actions.selecting ? <button type="button" className="library-link library-head-end" data-artifacts-select-mode="" onClick={() => actions.setSelecting(!actions.selecting)}>{t(actions.selecting ? "artifacts.actions.cancel" : "artifacts.bulk.select")}</button> : null}
    </div>
  );
}

interface LibraryResultsProps {
  readonly client: HostClient;
  /** The host has said whether it has artifacts. */
  readonly known: boolean;
  readonly library: ArtifactLibrary;
  readonly state: LibraryState;
  readonly actions: LibraryActions;
  readonly layout: ItemsLayout;
  /** Where the browsing list was left. */
  readonly position: ItemsPosition;
  /** The artifact open in the page (rowKey). */
  readonly openKey: string | null;
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
  readonly minute: number;
  readonly onOpen: (row: LibraryRow, newTab: boolean) => void;
}

export function LibraryResults(props: LibraryResultsProps) {
  const { library, state, actions, layout } = props;
  const t = useWebT();
  const locale = useWebLocale();
  const choice = JSON.stringify([libraryFilterKey(state), state.project?.key ?? null, state.machine, state.sort, layout === "side" ? state.layout : layout]);
  const onItemKey = (row: LibraryRow, event: KeyboardEvent) => {
    if (event.shiftKey || event.repeat) return;
    if (event.key === "s") void actions.star([row], row.artifact.starred !== true);
    else if (event.key === "e") void actions.archive([row]);
    else if (event.key === "x") { actions.setSelecting(true); actions.select(row, !actions.selected.has(row.key)); }
    else if (event.key === "/") document.querySelector<HTMLElement>("[data-artifacts-library] [data-artifacts-search]")?.focus();
    else return;
    event.preventDefault();
  };
  // Nothing to show yet: the host or the first machine has not answered, or others that may have something are on their way.
  const waiting = library.rows.length === 0 && (!props.known || library.loading || library.reading);
  // Without a list its place says what is missing; the library is not called empty while it may hold something.
  const missing = library.trouble.length > 0 && library.counts?.total !== 0;
  const gaps = hasLibraryGaps(library) ? <LibraryGaps gaps={library} onRetry={library.retry} onSearchAgain={library.searchAgain} /> : null;
  return (
    <>
      {waiting ? (
        <div className="library-loading" data-layout={layout} role="status" aria-label={t("artifacts.list.loading")}>
          {Array.from({ length: SKELETONS }, (_, i) => <div key={i} className="library-placeholder" aria-hidden="true"><span /><span /></div>)}
        </div>
      ) : library.rows.length === 0 ? (missing ? <div className="library-empty" role="status">{gaps}</div> : <LibraryEmpty state={state} gaps={gaps} />) : (
        <VirtualItems
          key={layout + choice}
          items={library.rows}
          layout={layout}
          label={t("artifacts.list.aria")}
          position={props.position}
          choice={choice}
          reveal={layout === "side" ? props.openKey : null}
          total={library.counts?.total ?? null}
          tail={library.hasMore}
          onReachEnd={library.loadMore}
          onItemKey={onItemKey}
          newLabel={(count) => t("artifacts.library.new", { count: count.toLocaleString(locale) })}
        >
          {(row, current) => (
            <LibraryItem
              client={props.client} row={row} layout={layout} view={state.view} sort={state.sort} minute={props.minute} current={current}
              projectTitle={row.artifact.projectId === undefined ? null : props.projectTitle(row.machine, row.artifact.projectId)}
              open={props.openKey === row.key} selecting={actions.selecting} selected={actions.selected.has(row.key)}
              onOpen={props.onOpen} onSelect={actions.select}
            />
          )}
        </VirtualItems>
      )}
      {actions.bar}
    </>
  );
}
