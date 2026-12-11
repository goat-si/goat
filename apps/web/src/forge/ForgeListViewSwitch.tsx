// Pull requests | Issues switch that leads the top toolbar row of both forge list screens, so moving between
// them keeps the same control in the same place.
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { cn } from "../lib/utils";

export type ForgeListView = "pulls" | "issues";

const VIEW_OPTIONS: ReadonlyArray<{ readonly value: ForgeListView; readonly labelKey: WebTranslationKey }> = [
  { value: "pulls", labelKey: "nav.pullRequests" },
  { value: "issues", labelKey: "pullRequestPanel.issues" },
];

/** Frame and option classes shared by the toolbar's segmented controls (this switch, row density). */
export const SEGMENTED_GROUP_CLASS =
  "inline-flex h-7 shrink-0 items-center rounded-md border border-border/70 bg-muted/40 p-0.5";

export function segmentedOptionClass(active: boolean): string {
  return cn(
    "inline-flex h-full cursor-pointer items-center rounded-sm px-2 text-xs transition-[background-color,color] duration-[90ms] ease-out hover:duration-0",
    active
      ? "bg-background font-medium text-foreground shadow-2xs ring-1 ring-border/70"
      : "text-muted-foreground hover:text-foreground",
  );
}

export function ForgeListViewSwitch({
  view,
  onChange,
}: {
  readonly view: ForgeListView;
  readonly onChange: (view: ForgeListView) => void;
}) {
  const webT = useWebT();
  return (
    <div role="group" aria-label={webT("pulls.viewAria")} data-forge-list-view={view} className={SEGMENTED_GROUP_CLASS}>
      {VIEW_OPTIONS.map((option) => {
        const active = view === option.value;
        return (
          <button
            key={option.value}
            type="button"
            aria-pressed={active}
            data-forge-list-view-option={option.value}
            onClick={() => {
              if (!active) onChange(option.value);
            }}
            className={segmentedOptionClass(active)}
          >
            {webT(option.labelKey)}
          </button>
        );
      })}
    </div>
  );
}
