// What the Artifacts page says when there is nothing to list, when a machine is missing, and after an archive.
import { useRef, useState, type ReactNode } from "react";
import { InfoIcon, TriangleAlertIcon } from "../../components/solar";
import { EmptyState } from "../../components/ui/empty.tsx";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../../components/ui/popover.tsx";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useWebT } from "../../i18n/index.ts";
import { useStableCallback } from "../../lib/useLatest.ts";
import { ArtifactsIcon } from "../ArtifactIcons.tsx";
import type { ArtifactLibrary } from "./useArtifactLibrary.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { clearLibraryFilters, setLibraryState, type LibraryState } from "./libraryState.ts";

function useMachineName(): (machine: MachineRef | null) => string {
  const t = useWebT();
  return (machine) => (machine === null ? t("artifacts.list.thisMachine") : machine.name || machine.nodeId);
}

/** gaps: why something may be missing all the same. */
export function LibraryEmpty({ state, gaps }: { readonly state: LibraryState; readonly gaps: ReactNode }) {
  const t = useWebT();
  const filtered = state.query !== "" || state.kind !== "" || state.purpose !== "" || state.project !== null || state.machine !== "";
  if (!filtered) {
    const everything = state.view === "all";
    return (
      <div className="library-empty" data-library-empty={state.view} role="status">
        <EmptyState icon={<ArtifactsIcon size={24} />} title={everything ? t("artifacts.list.empty") : t(`artifacts.library.empty.${state.view as "opened" | "starred" | "archived"}`)} description={t(everything ? "artifacts.well.body" : `artifacts.library.empty.${state.view as "opened" | "starred" | "archived"}Body`)} />
        {gaps}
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
      {gaps}
    </div>
  );
}

/** Why the list may be incomplete: machines that do not answer, are too old, or are still indexing. */
type Gaps = Pick<ArtifactLibrary, "trouble" | "limited" | "unsearched" | "indexing">;

export function hasLibraryGaps({ trouble, limited, unsearched, indexing }: Gaps): boolean {
  return trouble.length + limited.length + unsearched.length + indexing.length > 0;
}

interface LibraryGapsProps {
  readonly gaps: Gaps;
  /** The machines that did not answer are being asked again. */
  readonly retrying?: boolean;
  readonly onRetry: () => void;
  readonly onSearchAgain: () => void;
}

/** Each reason with the machines it is about and what helps. */
export function LibraryGaps({ gaps, retrying = false, onRetry, onSearchAgain }: LibraryGapsProps) {
  const t = useWebT();
  const name = useMachineName();
  const { trouble, unsearched, indexing } = gaps;
  const [first] = trouble;
  const limited = gaps.limited.filter((machine) => !trouble.some((one) => one.machine === machine));
  const names = (machines: readonly (MachineRef | null)[]) => machines.map(name).join(", ");
  return (
    <div className="library-gaps">
      {first ? (
        <div data-library-trouble="">
          <p>{trouble.length > 1 ? t("artifacts.library.trouble.many", { count: trouble.length }) : first.machine === null && first.message ? first.message : t("artifacts.library.trouble.one", { machine: name(first.machine) })}</p>
          {trouble.length > 1 ? <p className="library-gap-machines">{names(trouble.map((one) => one.machine))}</p> : null}
          <button type="button" className="library-button" aria-disabled={retrying} onClick={retrying ? undefined : onRetry}>{t("artifacts.offline.retry")}</button>
        </div>
      ) : null}
      {limited.length > 0 ? <p data-library-limited="">{t("artifacts.library.limited", { machines: names(limited) })}</p> : null}
      {unsearched.length > 0 ? <p data-library-unsearched="">{t("artifacts.library.unsearched", { machines: names(unsearched) })}</p> : null}
      {indexing.length > 0 ? (
        <div data-library-indexing="">
          <p>{t("artifacts.library.indexing", { machines: names(indexing) })}</p>
          <button type="button" className="library-button" onClick={onSearchAgain}>{t("artifacts.library.searchAgain")}</button>
        </div>
      ) : null}
    </div>
  );
}

/** One quiet mark while the list may be incomplete, with the reasons a press away: it never takes a row from the list. */
export function LibraryNotices({ library }: { readonly library: ArtifactLibrary }) {
  const t = useWebT();
  const name = useMachineName();
  // Asking again empties the library's trouble until the machines answer. What was asked about stays shown until every
  // answer is in, so the open popover and its button do not vanish under the press.
  const [asked, setAsked] = useState<ArtifactLibrary["trouble"]>([]);
  const retrying = asked.length > 0 && library.reading;
  if (asked.length > 0 && !library.reading) setAsked([]);
  const gaps: Gaps = retrying ? { ...library, trouble: asked } : library;
  const partial = hasLibraryGaps(gaps);
  const label = t("artifacts.library.partial");
  // Named, so that one more machine is said too.
  const machines = [...new Set([...gaps.trouble.map((one) => one.machine), ...gaps.limited, ...gaps.unsearched, ...gaps.indexing].map(name))].join(", ");
  const status = useRef<HTMLSpanElement | null>(null);
  // The mark and its popover go when the last machine has answered. The keyboard then stays where they stood.
  const mark = useRef<HTMLElement | null>(null);
  const holdMark = useStableCallback((el: HTMLElement | null) => {
    mark.current = el;
    return () => {
      mark.current = null;
      if (el !== null && el === document.activeElement) status.current?.focus();
    };
  });
  return (
    <>
      <span ref={status} className="artifact-sr-only" role="status" tabIndex={-1}>{partial ? label + " (" + machines + ")" : null}</span>
      {partial ? (
        <Popover>
          <HintTooltip label={label}>
            <PopoverTrigger ref={holdMark} className="library-icon-button library-notices" data-library-notices="" aria-label={label}>
              {gaps.trouble.length > 0 ? <TriangleAlertIcon size={16} aria-hidden /> : <InfoIcon size={16} aria-hidden />}
            </PopoverTrigger>
          </HintTooltip>
          <PopoverPopup align="start" width="md" contentGrows finalFocus={() => mark.current ?? status.current} data-library-notices-popup="">
            <PopoverTitle>{label}</PopoverTitle>
            <LibraryGaps gaps={gaps} retrying={retrying} onRetry={() => { setAsked(library.trouble); library.retry(); }} onSearchAgain={library.searchAgain} />
          </PopoverPopup>
        </Popover>
      ) : null}
    </>
  );
}

/** A bar over the list's lower edge: the selection's actions, or what was just done and how to undo it. */
export function LibraryBar({ label, children }: { readonly label: string; readonly children: ReactNode }) {
  return <div className="library-bar" role="group" aria-label={label}>{children}</div>;
}
