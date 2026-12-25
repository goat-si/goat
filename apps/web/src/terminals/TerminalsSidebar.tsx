// The Terminals workspace's sidebar (lane T2, cmux/Herdr-style): search, the + New terminal keycap with its machine and
// folder picker, status pills (All, Needs you, Working, Idle) and the terminals grouped by machine, needs-you first.
// Every row is two strict lines (ROW-TRUNCATE-01): status mark + title, then folder · program state or exit. A row
// opens its terminal in the stage; double-click or F2 renames it (a sticky title, as the pane header's rename).
import "../i18n/groups/terminals.ts";
import { useState, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { EmptyList } from "../components/ui/empty.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { CloseGlyph, TerminalGlyph } from "../mux/muxIcons.tsx";
import { programLabelKey, type TerminalItem } from "./terminalItems.ts";
import type { TerminalLocation } from "./terminalLocations.ts";
import { filterCounts, groupTerminals, TERMINAL_FILTERS, type TerminalFilter } from "./terminalsStatus.ts";
import { TerminalLauncher } from "./TerminalLauncher.tsx";
import { SearchGlyph } from "./terminalsIcons.tsx";
import { StatusDot } from "./StatusDot.tsx";

function RenameInput({ item, onDone }: { readonly item: TerminalItem; readonly onDone: (title: string | null | undefined) => void }) {
  const t = useWebT();
  return (
    <input
      className="goat-terminals-rename"
      aria-label={t("mux.terminal.renameInput")}
      defaultValue={item.title}
      autoFocus
      data-terminals-row-rename=""
      onKeyDown={(event) => {
        event.stopPropagation();
        if (isImeComposingEvent(event)) return;
        if (event.key === "Enter") onDone(event.currentTarget.value.trim() || null);
        else if (event.key === "Escape") { consumeEscape(event); onDone(undefined); }
      }}
      onBlur={(event) => onDone(event.currentTarget.value.trim() || null)}
    />
  );
}

function Row({ item, selected, onOpen, onRename, onClose }: {
  readonly item: TerminalItem;
  readonly selected: boolean;
  readonly onOpen: () => void;
  readonly onRename: (title: string | null) => void;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  const programKey = programLabelKey(item.program);
  const detail = !item.live || item.status === "exited" || item.status === "error"
    ? (item.exitCode !== null && item.exitCode !== 0 ? t("terminals.row.exitCode", { code: item.exitCode }) : t(`terminals.status.${item.status}`))
    : programKey ? t(programKey) : item.status === "needs_you" || item.status === "offline" ? t(`terminals.status.${item.status}`) : null;
  const sub = (
    <span className="goat-terminals-row-line goat-terminals-row-sub">
      <span className="goat-terminals-row-folder">{item.folder}</span>
      {detail ? <span className="goat-terminals-row-detail" data-terminals-row-detail="">{detail}</span> : null}
    </span>
  );
  return (
    <div className="goat-terminals-row" data-terminals-row={item.ref.terminalId} data-status={item.status} data-selected={selected ? "true" : "false"}>
      {renaming ? (
        <div className="goat-terminals-row-main" data-editing="true">
          <span className="goat-terminals-row-line">
            <StatusDot status={item.status} />
            <RenameInput item={item} onDone={(title) => { if (title !== undefined) onRename(title); setRenaming(false); }} />
          </span>
          {sub}
        </div>
      ) : (
        <button
          type="button"
          className="goat-terminals-row-main"
          aria-current={selected ? "true" : undefined}
          onClick={onOpen}
          onDoubleClick={() => setRenaming(true)}
          onKeyDown={(event) => { if (event.key === "F2") { event.preventDefault(); setRenaming(true); } }}
        >
          <span className="goat-terminals-row-line">
            <StatusDot status={item.status} />
            <span className="goat-terminals-row-title" data-terminals-row-title="">{item.title}</span>
          </span>
          {sub}
        </button>
      )}
      <HintTooltip label={t("terminals.row.close")} side="bottom">
        <button type="button" className="goat2-pane-btn goat-terminals-row-close" data-size="micro" aria-label={t("terminals.row.close")} data-terminals-row-close="" onClick={onClose}><CloseGlyph /></button>
      </HintTooltip>
    </div>
  );
}

export function TerminalsSidebar({ items, selectedKey, newShortcut, localName, onOpen, onRename, onClose, onOpenLocation }: {
  readonly items: readonly TerminalItem[];
  /** The terminal of the active tab's focused pane. */
  readonly selectedKey: string | null;
  readonly newShortcut: string;
  readonly localName: string;
  readonly onOpen: (item: TerminalItem) => void;
  readonly onRename: (item: TerminalItem, title: string | null) => void;
  readonly onClose: (item: TerminalItem) => void;
  readonly onOpenLocation: (location: TerminalLocation) => void;
}): ReactNode {
  const t = useWebT();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<TerminalFilter>("all");
  const [picker, setPicker] = useState(false);
  const counts = filterCounts(items, query);
  const groups = groupTerminals(items, filter, query);
  const multiMachine = new Set(items.map((item) => item.machineId)).size > 1;
  return (
    <P.Sidebar>
      <nav className="goat-terminals-sidebar" data-terminals-sidebar="" aria-label={t("terminals.list.aria")}>
        <label className="goat-terminals-search">
          <SearchGlyph />
          <input
            type="search"
            data-terminals-search=""
            aria-label={t("terminals.search.aria")}
            placeholder={t("terminals.search.placeholder")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => { if (event.key === "Escape" && query && !isImeComposingEvent(event)) { consumeEscape(event); setQuery(""); } }}
          />
        </label>
        <Popover open={picker} onOpenChange={setPicker}>
          <PopoverTrigger className="goat-terminals-new" data-terminals-new="" aria-keyshortcuts={newShortcut}>
            <TerminalGlyph size={14} />
            <span className="goat-terminals-new-label">{t("terminals.new.label")}</span>
            <kbd className="goat-terminals-new-kbd">{newShortcut}</kbd>
          </PopoverTrigger>
          <PopoverPopup className="goat-terminals-picker" padding="none" align="start" aria-label={t("terminals.new.title")}>
            <TerminalLauncher variant="popover" running={[]} localName={localName} onOpenTerminal={() => {}} onOpenLocation={(location) => { setPicker(false); onOpenLocation(location); }} />
          </PopoverPopup>
        </Popover>
        <div className="goat2-segmented goat-terminals-filters" data-fill="auto" role="group" aria-label={t("terminals.filter.aria")}>
          {TERMINAL_FILTERS.map((value) => (
            <button key={value} type="button" className="goat2-segment" data-terminals-filter={value} aria-pressed={filter === value} onClick={() => setFilter(value)}>
              <span className="goat-terminals-filter-label">{t(`terminals.filter.${value}`)}</span>
              {value === "needs_you" && counts.needs_you > 0 ? <span className="goat-terminals-filter-count" data-terminals-needs-count="">{counts.needs_you}</span> : null}
            </button>
          ))}
        </div>
        <div className="goat-terminals-list" data-terminals-list="">
          {items.length === 0 ? <EmptyList>{t("terminals.list.empty", { shortcut: newShortcut })}</EmptyList>
            : groups.length === 0 ? <EmptyList>{t("terminals.list.noMatch")}</EmptyList> : null}
          {groups.map((group) => (
            <section key={group.machineId} data-terminals-machine={group.machineId} aria-label={group.machineName}>
              {multiMachine ? <div className="goat-terminals-machine-label">{group.machineName}</div> : null}
              {group.items.map((item) => (
                <Row key={item.key} item={item} selected={item.key === selectedKey} onOpen={() => onOpen(item)} onRename={(title) => onRename(item, title)} onClose={() => onClose(item)} />
              ))}
            </section>
          ))}
        </div>
      </nav>
    </P.Sidebar>
  );
}
