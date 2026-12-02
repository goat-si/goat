// In-page search and section quick-jump card for Settings › General.
// Filters General page rows and other Settings pages using the shared keyword index.
import { useRef, useState, type KeyboardEvent } from "react";
import { scrollToSettingsTarget } from "@v1/surfaces/settings";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  GENERAL_SECTION_ANCHORS,
  searchGeneralPageAndOtherSettings,
  type SettingsPagePath,
  type SettingsSearchEntry,
} from "../settingsSearch.ts";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export interface GeneralSettingsSearchBarProps {
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
}

const OPTION_ID_PREFIX = "general-settings-search-option-";
const LISTBOX_ID = "general-settings-search-listbox";

function optionId(entry: SettingsSearchEntry): string {
  return `${OPTION_ID_PREFIX}${entry.id}`;
}

function scopeLabel(entry: SettingsSearchEntry, webT: WebTranslate): string {
  return entry.scope === "host"
    ? webT("settings.general.search.scopeHost")
    : webT("settings.general.search.scopeDevice");
}

export function GeneralSettingsSearchBar({
  onOpenSettings,
}: GeneralSettingsSearchBarProps = {}) {
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  const trimmedQuery = query.trim();
  const hasQuery = trimmedQuery.length > 0;
  const { onThisPage, otherPages } = hasQuery
    ? searchGeneralPageAndOtherSettings(trimmedQuery)
    : { onThisPage: [] as ReadonlyArray<SettingsSearchEntry>, otherPages: [] as ReadonlyArray<SettingsSearchEntry> };

  const allResults: ReadonlyArray<SettingsSearchEntry> = [...onThisPage, ...otherPages];
  const clampedActiveIndex =
    allResults.length === 0 ? -1 : Math.min(Math.max(activeIndex, 0), allResults.length - 1);
  const activeEntry = clampedActiveIndex >= 0 ? allResults[clampedActiveIndex] : undefined;

  const clearSearch = () => {
    setQuery("");
    setActiveIndex(0);
  };

  const activateEntry = (entry: SettingsSearchEntry) => {
    if (entry.path === "/settings/general") {
      scrollToSettingsTarget(entry.targetId ?? entry.id, { highlight: true });
    } else {
      onOpenSettings?.(entry.path, entry.targetId);
    }
    clearSearch();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(event)) return;

    if (event.key === "Escape") {
      if (query.length > 0) {
        event.preventDefault();
        clearSearch();
      }
      return;
    }

    if (!hasQuery || allResults.length === 0) return;

    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((current) => {
        const safe = current >= 0 && current < allResults.length ? current : 0;
        return (safe + 1) % allResults.length;
      });
      return;
    }

    if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((current) => {
        const safe = current >= 0 && current < allResults.length ? current : 0;
        return (safe - 1 + allResults.length) % allResults.length;
      });
      return;
    }

    if (event.key === "Enter") {
      const target = activeEntry ?? allResults[0];
      if (!target) return;
      event.preventDefault();
      activateEntry(target);
    }
  };

  return (
    <div className="rounded-xl border border-border/70 bg-card/50 px-3 py-3 sm:px-4">
      <div className="relative flex items-center">
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          aria-hidden="true"
          className="pointer-events-none absolute left-2.5 text-muted-foreground"
        >
          <circle
            cx="11"
            cy="11"
            r="7"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
          />
          <path
            d="m20 20-3.5-3.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
          />
        </svg>
        <input
          ref={inputRef}
          type="search"
          role="combobox"
          value={query}
          data-general-settings-search=""
          aria-label={webT("settings.general.search.ariaLabel")}
          aria-expanded={hasQuery}
          aria-controls={hasQuery ? LISTBOX_ID : undefined}
          aria-autocomplete="list"
          aria-activedescendant={activeEntry ? optionId(activeEntry) : undefined}
          placeholder={webT("settings.general.search.placeholder")}
          onChange={(event) => {
            setQuery(event.target.value);
            setActiveIndex(0);
          }}
          onKeyDown={handleKeyDown}
          className="h-8 w-full rounded-lg border border-border/80 bg-background/80 pl-8 pr-8 text-sm text-foreground placeholder:text-muted-foreground/80 focus-visible:border-ring focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 [&::-webkit-search-cancel-button]:appearance-none [&::-webkit-search-decoration]:appearance-none"
        />
        {query.length > 0 ? (
          <button
            type="button"
            aria-label={webT("settings.general.search.clearAria")}
            onClick={() => {
              clearSearch();
              inputRef.current?.focus();
            }}
            className="absolute right-1.5 inline-flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent/70 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
              <path
                d="M18 6 6 18M6 6l12 12"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
              />
            </svg>
          </button>
        ) : null}
      </div>

      {hasQuery ? (
        <div
          id={LISTBOX_ID}
          role="listbox"
          aria-label={webT("settings.general.search.resultsAria")}
          className="mt-2.5 flex flex-col gap-3"
        >
          {allResults.length === 0 ? (
            <p className="px-2 py-2 text-xs text-muted-foreground">
              {webT("settings.general.search.noResults")}
            </p>
          ) : (
            <>
              {onThisPage.length > 0 ? (
                <div className="flex flex-col gap-1">
                  <div className="px-2 pb-0.5 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
                    {webT("settings.general.search.onThisPage")}
                  </div>
                  {onThisPage.map((entry, index) => {
                    const isActive = index === clampedActiveIndex;
                    return (
                      <button
                        key={entry.id}
                        id={optionId(entry)}
                        type="button"
                        role="option"
                        aria-selected={isActive}
                        onMouseEnter={() => setActiveIndex(index)}
                        onClick={() => activateEntry(entry)}
                        className={`flex w-full flex-col gap-0.5 rounded-lg px-2.5 py-2 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${
                          isActive
                            ? "bg-accent text-accent-foreground"
                            : "hover:bg-accent/50"
                        }`}
                      >
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-sm font-medium text-foreground">
                            {entry.title}
                          </span>
                          <span className="rounded-md bg-muted px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground">
                            {entry.section}
                          </span>
                          <span className="rounded-full border border-border/70 bg-background/70 px-2 py-0.5 text-[11px] text-muted-foreground">
                            {scopeLabel(entry, webT)}
                          </span>
                        </div>
                        <span className="text-xs leading-relaxed text-muted-foreground">
                          {entry.description}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ) : null}

              {otherPages.length > 0 ? (
                <div className="flex flex-col gap-1">
                  <div className="px-2 pb-0.5 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
                    {webT("settings.general.search.otherPages")}
                  </div>
                  {otherPages.map((entry, index) => {
                    const flatIndex = onThisPage.length + index;
                    const isActive = flatIndex === clampedActiveIndex;
                    return (
                      <button
                        key={entry.id}
                        id={optionId(entry)}
                        type="button"
                        role="option"
                        aria-selected={isActive}
                        onMouseEnter={() => setActiveIndex(flatIndex)}
                        onClick={() => activateEntry(entry)}
                        className={`flex w-full flex-col gap-0.5 rounded-lg px-2.5 py-2 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${
                          isActive
                            ? "bg-accent text-accent-foreground"
                            : "hover:bg-accent/50"
                        }`}
                      >
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-sm font-medium text-foreground">
                            {entry.title}
                          </span>
                          <span className="rounded-md bg-muted px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground">
                            {webT("settings.topbar.breadcrumb", { section: entry.pageLabel })}
                          </span>
                        </div>
                        <span className="text-xs leading-relaxed text-muted-foreground">
                          {entry.description}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </>
          )}
        </div>
      ) : (
        <div
          data-general-section-jumps=""
          role="navigation"
          aria-label={webT("settings.general.search.sectionsAria")}
          className="mt-2.5 flex flex-wrap items-center gap-1.5"
        >
          {GENERAL_SECTION_ANCHORS.map((anchor) => (
            <button
              key={anchor.id}
              type="button"
              onClick={() => {
                scrollToSettingsTarget(anchor.id, { highlight: true });
              }}
              className="rounded-md border border-border/60 bg-background/70 px-2.5 py-1 text-xs font-medium text-muted-foreground transition-colors hover:border-border hover:bg-accent/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              {anchor.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
