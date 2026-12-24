// The pull request toolbar's one menu for choices people change rarely: where to look, row density and sort order.
// The button carries a dot while any of them differs from its default (DESIGN.md PHIL-02).
import { useId } from "react";
import { SlidersHorizontalIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import {
  Menu,
  MenuGroupLabel,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuRadioItemIndicator,
  MenuSeparator,
  MenuTrigger,
} from "../components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import type { PullRequestListScope } from "./pullRequestSearch.logic.ts";
import {
  DEFAULT_PULL_REQUEST_FILTERS,
  type PullRequestRowDensity,
  type PullRequestScreenFilters,
  type PullRequestSortOption,
} from "./pullRequestsScreen.logic.ts";

const DEFAULT_SCOPE: PullRequestListScope = "workspace";

const SCOPE_OPTIONS: ReadonlyArray<{ readonly value: PullRequestListScope; readonly labelKey: WebTranslationKey }> = [
  { value: "workspace", labelKey: "pulls.scope.workspace" },
  { value: "github", labelKey: "pulls.scope.github" },
];

const DENSITY_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestRowDensity;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "detailed", labelKey: "pulls.density.detailed" },
  { value: "compact", labelKey: "pulls.density.compact" },
];

const SORT_OPTIONS: ReadonlyArray<{
  readonly value: PullRequestSortOption;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "ready", labelKey: "pulls.sort.ready" },
  { value: "blocked", labelKey: "pulls.sort.blocked" },
  { value: "updated", labelKey: "pulls.sort.updated" },
  { value: "newest", labelKey: "pulls.sort.newest" },
  { value: "oldest", labelKey: "pulls.sort.oldest" },
  { value: "largest", labelKey: "pulls.sort.largest" },
  { value: "smallest", labelKey: "pulls.sort.smallest" },
];

/** The label of a choice with a tick at the row's end while it is the current one, so the fill never carries it alone. */
function ChosenLabel({ children }: { readonly children: string }) {
  return (
    <span className="flex items-center justify-between gap-2">
      <span className="min-w-0 truncate">{children}</span>
      <MenuRadioItemIndicator />
    </span>
  );
}

export function PullRequestsViewMenu({
  filters,
  scope,
  labelClassName,
  onScopeChange,
  onUpdateFilters,
}: {
  readonly filters: Pick<PullRequestScreenFilters, "density" | "sort">;
  /** Present when the host can search across repositories. */
  readonly scope?: PullRequestListScope | undefined;
  readonly labelClassName: string;
  readonly onScopeChange?: ((scope: PullRequestListScope) => void) | undefined;
  readonly onUpdateFilters: (patch: Partial<PullRequestScreenFilters>) => void;
}) {
  const webT = useWebT();
  const changedId = useId();
  const changed = [
    scope !== undefined && scope !== DEFAULT_SCOPE ? SCOPE_OPTIONS.find((option) => option.value === scope) : undefined,
    filters.density !== DEFAULT_PULL_REQUEST_FILTERS.density
      ? DENSITY_OPTIONS.find((option) => option.value === filters.density)
      : undefined,
    filters.sort !== DEFAULT_PULL_REQUEST_FILTERS.sort
      ? SORT_OPTIONS.find((option) => option.value === filters.sort)
      : undefined,
  ].flatMap((option) => (option ? [webT(option.labelKey)] : []));
  const changedText = changed.join(" · ");

  return (
    <Menu>
      {/* No tooltip here: focus returns to this button when the menu closes, and an open tooltip would take the Escape
          that closes the detail pane. */}
      <MenuTrigger
        render={
          <Button
            size="sm"
            variant="outline"
            aria-label={webT("pulls.displayAria")}
            aria-describedby={changedText ? changedId : undefined}
            data-pulls-view-menu=""
          />
        }
      >
        <span aria-hidden="true" className="relative inline-flex shrink-0">
          <SlidersHorizontalIcon className="size-3.5" />
          {changedText ? (
            <span data-pulls-view-changed="" className="absolute -top-1 -right-1 size-1.5 rounded-full bg-foreground" />
          ) : null}
        </span>
        <span className={labelClassName}>{webT("pulls.display")}</span>
        {changedText ? (
          <span id={changedId} className="sr-only">
            {changedText}
          </span>
        ) : null}
      </MenuTrigger>
      {/* data-popup: the screen's J/K, arrow and Escape handlers stand back while it is open. */}
      <MenuPopup align="end" className="w-56" data-popup="">
        {scope !== undefined && onScopeChange ? (
          <>
            <MenuRadioGroup
              data-pulls-scope=""
              value={scope}
              onValueChange={(next) => onScopeChange(next as PullRequestListScope)}
            >
              <MenuGroupLabel>{webT("pulls.scopeAria")}</MenuGroupLabel>
              {SCOPE_OPTIONS.map((option) => {
                const item = (
                  <MenuRadioItem key={option.value} value={option.value} data-pulls-scope-option={option.value}>
                    <ChosenLabel>{webT(option.labelKey)}</ChosenLabel>
                  </MenuRadioItem>
                );
                if (option.value !== "github") return item;
                return (
                  <Tooltip key={option.value}>
                    <TooltipTrigger render={item} />
                    <TooltipPopup side="left">{webT("pulls.scope.githubHint")}</TooltipPopup>
                  </Tooltip>
                );
              })}
            </MenuRadioGroup>
            <MenuSeparator />
          </>
        ) : null}
        <MenuRadioGroup
          data-pulls-density-toggle=""
          data-pulls-density={filters.density}
          value={filters.density}
          onValueChange={(next) => onUpdateFilters({ density: next as PullRequestRowDensity })}
        >
          <MenuGroupLabel>{webT("pulls.density.aria")}</MenuGroupLabel>
          {DENSITY_OPTIONS.map((option) => (
            <MenuRadioItem key={option.value} value={option.value} data-pulls-density-option={option.value}>
              <ChosenLabel>{webT(option.labelKey)}</ChosenLabel>
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
        <MenuSeparator />
        <MenuRadioGroup
          data-pulls-sort={filters.sort}
          value={filters.sort}
          onValueChange={(next) => onUpdateFilters({ sort: next as PullRequestSortOption })}
        >
          <MenuGroupLabel>{webT("pulls.sortAria")}</MenuGroupLabel>
          {SORT_OPTIONS.map((option) => (
            <MenuRadioItem key={option.value} value={option.value} data-pulls-sort-option={option.value}>
              <ChosenLabel>{webT(option.labelKey)}</ChosenLabel>
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
      </MenuPopup>
    </Menu>
  );
}
