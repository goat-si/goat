// Pull requests | Issues switch that leads the top toolbar row of both forge list screens, so moving between
// them keeps the same control in the same place.
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";

export type ForgeListView = "pulls" | "issues";

const VIEW_OPTIONS: ReadonlyArray<{ readonly value: ForgeListView; readonly labelKey: WebTranslationKey }> = [
  { value: "pulls", labelKey: "nav.pullRequests" },
  { value: "issues", labelKey: "pullRequestPanel.issues" },
];

export function ForgeListViewSwitch({
  view,
  onChange,
}: {
  readonly view: ForgeListView;
  readonly onChange: (view: ForgeListView) => void;
}) {
  const webT = useWebT();
  return (
    <div role="group" aria-label={webT("pulls.viewAria")} data-forge-list-view={view} className="goat2-segmented shrink-0">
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
            className="goat2-segment"
          >
            {webT(option.labelKey)}
          </button>
        );
      })}
    </div>
  );
}
