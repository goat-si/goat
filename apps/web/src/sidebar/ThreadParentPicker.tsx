import { useState } from "react";
import { Dialog, DialogDescription, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { Goat2SidebarCard as Card } from "./cardShell.ts";

export default function ThreadParentPicker({ rows, source, accepts, onClose, onPick }: {
  rows: ReadonlyMap<string, Card>;
  source: Card;
  accepts: (source: Card, target: Card) => boolean;
  onClose: () => void;
  onPick: (key: string) => void;
}) {
  const t = useWebT();
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(50);
  const term = query.trim().toLocaleLowerCase();
  const matches = [...rows].filter(([, card]) =>
    (!term || card.title.toLocaleLowerCase().includes(term) || card.id.toLocaleLowerCase().includes(term))
    && accepts(source, card),
  ).sort(([, a], [, b]) => b.updatedAt.localeCompare(a.updatedAt));
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-thread-parent-picker="" className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("sidebar.move.under")}</DialogTitle>
          <DialogDescription className="truncate">{source.title}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex min-h-0 flex-col gap-2">
          <Input nativeInput autoFocus type="search" aria-label={t("split.search")} placeholder={t("split.search")}
            value={query} onChange={(event) => { setQuery(event.target.value); setLimit(50); }}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !isImeComposingEvent(event) && matches[0]) {
                event.preventDefault();
                onPick(matches[0][0]);
              }
            }} />
          <div className="flex max-h-[50vh] flex-col overflow-y-auto">
            {matches.length === 0 && <p className="p-2 text-sm text-muted-foreground">{t("sidebar.search.noResults")}</p>}
            {matches.slice(0, limit).map(([key, card]) => (
              <button type="button" key={key} className="flex shrink-0 flex-col rounded-md px-2 py-1 text-left text-sm hover:bg-sidebar-row-hover focus-visible:bg-sidebar-row-hover"
                onClick={() => onPick(key)}>
                <span className="w-full truncate">{card.title}</span>
                <span className="w-full truncate text-xs text-muted-foreground">{card.id}</span>
              </button>
            ))}
            {matches.length > limit && (
              <button type="button" className="shrink-0 rounded-md p-2 text-sm hover:bg-sidebar-row-hover"
                onClick={() => setLimit(limit + 50)}>
                {t("sidebar.list.showMore", { count: Math.min(50, matches.length - limit) })}
              </button>
            )}
          </div>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}
