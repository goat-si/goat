// The search field, the order and the layout above the library's list.
import type { KeyboardEvent } from "react";
import { useWebT } from "../../i18n/index.ts";
import { consumeEscape } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import type { ArtifactLibrarySearchIn, ArtifactLibrarySort } from "../../host/artifacts.ts";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip.tsx";
import { ArtifactCloseIcon } from "../ArtifactIcons.tsx";
import { LibraryGridIcon, LibraryListIcon, LibrarySearchIcon } from "./LibraryIcons.tsx";
import { setLibraryState, typeLibrarySearch, type LibraryState } from "./libraryState.ts";

const SORTS = ["updated", "created", "title"] as const;
const SEARCH_IN = ["title", "content"] as const;
const LAYOUTS = [{ layout: "grid", icon: <LibraryGridIcon /> }, { layout: "list", icon: <LibraryListIcon /> }] as const;

/** Moves the keyboard from the search field into the list. */
function focusFirstItem(from: HTMLElement): boolean {
  const button = from.closest("[data-artifacts-library]")?.querySelector<HTMLElement>("[data-library-current] button") ?? null;
  button?.focus();
  return button !== null;
}

export function LibraryTools({ state }: { readonly state: LibraryState }) {
  const t = useWebT();
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape" && state.typed !== "") { consumeEscape(event); typeLibrarySearch("", false); }
    else if (event.key === "ArrowDown" && focusFirstItem(event.currentTarget)) event.preventDefault();
  };
  return (
    <div className="library-tools">
      <label className="library-search">
        <LibrarySearchIcon />
        <input
          type="search"
          data-artifacts-search=""
          aria-label={t("artifacts.list.searchAria")}
          placeholder={t(state.in === "content" ? "artifacts.library.searchPlaceholder.content" : "artifacts.library.searchPlaceholder")}
          autoComplete="off"
          maxLength={200}
          value={state.typed}
          onChange={(event) => typeLibrarySearch(event.target.value, (event.nativeEvent as InputEvent).isComposing === true)}
          onCompositionEnd={(event) => typeLibrarySearch(event.currentTarget.value, false)}
          onKeyDown={onKeyDown}
        />
        {state.typed === "" ? <kbd aria-hidden="true">/</kbd> : <button type="button" className="library-icon-button" aria-label={t("artifacts.library.clearSearch")} onClick={() => typeLibrarySearch("", false)}><ArtifactCloseIcon /></button>}
      </label>
      <select className="library-sort" data-library-search-in="" aria-label={t("artifacts.library.searchIn")} value={state.in} onChange={(event) => setLibraryState({ in: event.target.value as ArtifactLibrarySearchIn })}>
        {SEARCH_IN.map((one) => <option key={one} value={one}>{t(`artifacts.library.searchIn.${one}`)}</option>)}
      </select>
      <select className="library-sort library-sort-end" data-library-sort="" aria-label={t("artifacts.filters.sort")} value={state.sort} onChange={(event) => setLibraryState({ sort: event.target.value as ArtifactLibrarySort })}>
        {SORTS.map((sort) => <option key={sort} value={sort}>{t(`artifacts.filters.${sort}`)}</option>)}
      </select>
      <div className="library-layout" role="group" aria-label={t("artifacts.library.layout")}>
        {LAYOUTS.map(({ layout, icon }) => (
          <Tooltip key={layout}>
            <TooltipTrigger render={<button type="button" className="library-icon-button" data-library-layout={layout} aria-label={t(`artifacts.library.layout.${layout}`)} aria-pressed={state.layout === layout} onClick={() => setLibraryState({ layout })} />}>{icon}</TooltipTrigger>
            <TooltipPopup side="bottom">{t(`artifacts.library.layout.${layout}`)}</TooltipPopup>
          </Tooltip>
        ))}
      </div>
    </div>
  );
}
