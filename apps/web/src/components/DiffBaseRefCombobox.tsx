import { CheckIcon, ChevronDownIcon } from "~/components/solar";
import { filterBaseRefChoices, type BaseRefChoice } from "../lib/baseRefChoices";
import { Button } from "./ui/button";
import { Switch } from "./ui/switch";
import {
  Combobox,
  ComboboxEmpty,
  ComboboxItem,
  ComboboxList,
  ComboboxPopup,
  ComboboxSearchInput,
  ComboboxTrigger,
} from "./ui/combobox";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";

const AUTOMATIC_BASE_REF = "__automatic_base_ref__";

export function DiffBaseRefCombobox({
  baseRefChoices,
  baseRefQuery,
  setBaseRefQuery,
  selectedBaseRef,
  comparisonBaseRef,
  selectBranchBaseRef,
}: {
  readonly baseRefChoices: ReadonlyArray<BaseRefChoice>;
  readonly baseRefQuery: string;
  readonly setBaseRefQuery: (query: string) => void;
  readonly selectedBaseRef: string | null;
  readonly comparisonBaseRef: string;
  readonly selectBranchBaseRef: (baseRef: string | null) => void;
}) {
  const matchingBaseRefChoices = filterBaseRefChoices(baseRefChoices, baseRefQuery);
  const valueForBaseRefChoice = (choice: BaseRefChoice) =>
    selectedBaseRef && selectedBaseRef === choice.remote?.name
      ? selectedBaseRef
      : (choice.local?.name ?? choice.remote?.name ?? choice.id);
  const baseRefChoiceByItem = new Map(
    baseRefChoices.map((choice) => [valueForBaseRefChoice(choice), choice]),
  );
  const baseRefItems = [AUTOMATIC_BASE_REF, ...baseRefChoiceByItem.keys()];
  const filteredBaseRefItems = [
    ...(baseRefQuery.trim().length === 0 ? [AUTOMATIC_BASE_REF] : []),
    ...matchingBaseRefChoices.map(valueForBaseRefChoice),
  ];

  return (
    <Combobox
      items={baseRefItems}
      filteredItems={filteredBaseRefItems}
      value={selectedBaseRef ?? AUTOMATIC_BASE_REF}
      onOpenChange={(open) => {
        if (!open) setBaseRefQuery("");
      }}
      onValueChange={(value) => {
        if (!value) return;
        selectBranchBaseRef(value === AUTOMATIC_BASE_REF ? null : value);
      }}
      autoHighlight
    >
      <ComboboxTrigger
        render={<Button variant="ghost-muted" size="xs" />}
        className="min-w-9 max-w-48 shrink redesign:shrink-0"
        aria-label={`Change comparison target. Currently ${comparisonBaseRef}`}
      >
        <span className="min-w-0 truncate">{comparisonBaseRef}</span>
        <ChevronDownIcon className="size-3.5 shrink-0 opacity-70" />
      </ComboboxTrigger>
      <ComboboxPopup
        align="start"
        className="w-72 min-w-0 max-w-[calc(100vw-1rem)] overflow-hidden"
      >
        <ComboboxSearchInput
          placeholder="Search refs..."
          value={baseRefQuery}
          onChange={(event) => setBaseRefQuery(event.target.value)}
        />
        <div className="grid shrink-0 grid-cols-[1rem_minmax(0,1fr)] items-center gap-2 border-b border-border/70 ps-3 pe-6.5 pt-2 pb-1.5 font-medium text-3xs text-muted-foreground uppercase tracking-wide">
          <span aria-hidden="true" />
          <div className="grid min-w-0 grid-cols-[minmax(0,1fr)_2rem] items-center">
            <span>Branch</span>
            <span className="text-right">Remote</span>
          </div>
        </div>
        <ComboboxEmpty>No matching refs.</ComboboxEmpty>
        <ComboboxList className="min-w-0 overflow-x-hidden" scrollAreaClassName="max-h-64">
          {(item: string) => {
            if (item === AUTOMATIC_BASE_REF) {
              return (
                <ComboboxItem
                  key={AUTOMATIC_BASE_REF}
                  className="w-full min-w-0 grid-cols-[1rem_minmax(0,1fr)]"
                  value={AUTOMATIC_BASE_REF}
                >
                  <span className="block min-w-0 truncate">Automatic</span>
                </ComboboxItem>
              );
            }
            const choice = baseRefChoiceByItem.get(item);
            if (!choice) return null;
            const hasBoth = choice.local !== null && choice.remote !== null;
            const useRemote = choice.remote?.name === item;
            return (
              <ComboboxItem
                key={choice.id}
                className="w-full min-w-0 grid-cols-[1rem_minmax(0,1fr)]"
                value={item}
              >
                <div className="grid w-full min-w-0 grid-cols-[minmax(0,1fr)_2rem] items-center overflow-hidden">
                  <span className="block min-w-0 truncate pe-2">{choice.label}</span>
                  {hasBoth ? (
                    <div
                      className="flex justify-end"
                      onClick={(event) => event.stopPropagation()}
                      onPointerDown={(event) => event.stopPropagation()}
                    >
                      <Switch
                        aria-label={`Use remote version of ${choice.label}`}
                        checked={useRemote}
                        className="[--thumb-size:--spacing(3)]"
                        onCheckedChange={(checked) => {
                          const nextRef = checked ? choice.remote?.name : choice.local?.name;
                          if (nextRef) selectBranchBaseRef(nextRef);
                        }}
                      />
                    </div>
                  ) : choice.remote ? (
                    <Tooltip>
                      <TooltipTrigger
                        render={
                          <span className="flex justify-end text-muted-foreground">
                            <CheckIcon role="img" aria-label="Remote only" className="size-3" />
                          </span>
                        }
                      />
                      <TooltipPopup side="top">Remote only</TooltipPopup>
                    </Tooltip>
                  ) : null}
                </div>
              </ComboboxItem>
            );
          }}
        </ComboboxList>
      </ComboboxPopup>
    </Combobox>
  );
}
