// Theme Studio > Sidebar: which line of a two-line thread row each item sits on, and in what order. Every change shows and
// saves at once. The title, the status and the row's actions cannot be taken away.
import { useSyncExternalStore } from "react";
import { ArrowDownIcon, ArrowUpIcon, XIcon } from "~/components/solar";
import { savePersonLayout, useAppearancePaletteState } from "../../appearanceHostSync.ts";
import { Button } from "../../components/ui/button";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { getDeviceRowSlots, setDeviceRowSlots, subscribeDeviceRowSlots } from "../../sidebar/deviceRowSlots.ts";
import {
  DEFAULT_ROW_SLOTS,
  MAX_ROW_SPACERS,
  readRowSlots,
  ROW_SLOT_ITEMS,
  ROW_SLOT_LINES,
  rowSlotsToLayout,
  UNAVAILABLE_ROW_ITEMS,
  type RowSlotItem,
  type RowSlots,
} from "../../sidebar/sidebarRowSlots.ts";
import { StudioChoice, StudioSection } from "./StudioFields.tsx";

const PLACES = [...ROW_SLOT_LINES, "hidden"] as const;
type Place = (typeof PLACES)[number];

async function save(slots: RowSlots | null): Promise<void> {
  const layout = slots ? rowSlotsToLayout(slots) : null;
  const onHost = await savePersonLayout({ sidebarRowSlots: layout ?? {} });
  setDeviceRowSlots(onHost ? null : layout);
}

export function StudioRows() {
  const webT = useWebT();
  const { layout } = useAppearancePaletteState();
  const device = useSyncExternalStore(subscribeDeviceRowSlots, getDeviceRowSlots, () => null);
  const custom = readRowSlots((layout as { readonly sidebarRowSlots?: unknown } | null)?.sidebarRowSlots) ?? readRowSlots(device);
  const slots = custom ?? DEFAULT_ROW_SLOTS;
  const change = (next: RowSlots) => void save(next);
  const replace = (place: Place, items: ReadonlyArray<RowSlotItem>) => change({ ...slots, [place]: items });

  const move = (place: Place, index: number, by: -1 | 1) => {
    const items = [...slots[place]];
    const [item] = items.splice(index, 1);
    if (item) items.splice(index + by, 0, item);
    replace(place, items);
  };
  const send = (from: Place, index: number, to: Place) => {
    const item = slots[from][index];
    if (!item || from === to) return;
    change({ ...slots, [from]: slots[from].filter((_, at) => at !== index), [to]: [...slots[to], item] });
  };
  const spacers = ROW_SLOT_LINES.flatMap((line) => slots[line]).filter((item) => item.id === "spacer").length;

  return (
    <div className="flex flex-col gap-4">
      <p className="theme-studio-hint">{webT("themeStudio.rows.hint")}</p>
      {PLACES.map((place) => (
        <StudioSection key={place} title={webT(`themeStudio.rows.${place}` as WebTranslationKey)}>
          <ul className="m-0 flex list-none flex-col p-0" data-studio-row-line={place}>
            {slots[place].map((item, index) => {
              if (UNAVAILABLE_ROW_ITEMS.has(item.id)) return null;
              const name = webT(`themeStudio.rows.item.${item.id}` as WebTranslationKey);
              const options: readonly string[] = ROW_SLOT_ITEMS[item.id];
              const places = PLACES.filter((to) => to !== "hidden" || (item.id !== "title" && item.id !== "spacer"));
              return (
                <li key={item.id === "spacer" ? `spacer-${index}` : item.id} className="flex min-h-8 items-center gap-1 text-sm">
                  <span className="min-w-0 flex-1 truncate">{name}</span>
                  {options.length > 0 && place !== "hidden" ? (
                    <StudioChoice
                      quiet
                      className="w-28 min-w-0"
                      label={webT("themeStudio.rows.styleOf", { item: name })}
                      value={item.option ?? options[0] ?? ""}
                      options={options.map((value) => ({ value, label: webT(`themeStudio.rows.option.${value}` as WebTranslationKey) }))}
                      onChange={(option) => replace(place, slots[place].map((other, at) => (at === index ? { ...other, option } : other)))}
                    />
                  ) : null}
                  {item.id === "spacer" ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      aria-label={webT("themeStudio.rows.removeSpacer")}
                      onClick={() => replace(place, slots[place].filter((_, at) => at !== index))}
                    >
                      <XIcon />
                    </Button>
                  ) : (
                    <StudioChoice
                      quiet
                      className="w-28 min-w-0"
                      label={webT("themeStudio.rows.lineOf", { item: name })}
                      value={place}
                      options={places.map((value) => ({ value, label: webT(`themeStudio.rows.${value}` as WebTranslationKey) }))}
                      onChange={(to) => send(place, index, to)}
                    />
                  )}
                  <Button type="button" variant="ghost" size="icon-xs" disabled={index === 0 || place === "hidden"} aria-label={webT("themeStudio.rows.earlier", { item: name })} onClick={() => move(place, index, -1)}>
                    <ArrowUpIcon />
                  </Button>
                  <Button type="button" variant="ghost" size="icon-xs" disabled={index === slots[place].length - 1 || place === "hidden"} aria-label={webT("themeStudio.rows.later", { item: name })} onClick={() => move(place, index, 1)}>
                    <ArrowDownIcon />
                  </Button>
                </li>
              );
            })}
          </ul>
          {place === "hidden" ? null : (
            <button type="button" className="theme-studio-quiet self-start" disabled={spacers >= MAX_ROW_SPACERS} onClick={() => replace(place, [...slots[place], { id: "spacer", option: null }])}>
              {webT("themeStudio.rows.addSpacer")}
            </button>
          )}
        </StudioSection>
      ))}
      <Button type="button" variant="outline" size="compact" className="self-start" disabled={custom === null} onClick={() => void save(null)}>
        {webT("themeStudio.rows.reset")}
      </Button>
    </div>
  );
}
