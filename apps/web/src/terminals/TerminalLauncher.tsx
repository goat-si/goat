// The quick launcher (lane T2): the body of an empty pane and of + New terminal's popover. It lists running terminals
// not shown in any pane (pane variant) and the folders a shell can open in, grouped by machine (default first). Arrow
// keys move through the list, Enter opens, so a new terminal is a keystroke away.
import "../i18n/groups/terminals.ts";
import { useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { executionMachineBlocksStart } from "@goat2/client";
import { ExecutionMachineNotice, useExecutionMachine } from "../executionMachine.tsx";
import { beginNewThreadDraft } from "../newThreadDraft.ts";
import { currentPalettePort } from "../palette/palettePort.ts";
import { useCardsSelector } from "../host/HostProvider.tsx";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { TerminalGlyph } from "../mux/muxIcons.tsx";
import { groupLocations, terminalLocations, type TerminalLocation } from "./terminalLocations.ts";
import type { TerminalItem } from "./terminalItems.ts";
import { matchesQuery } from "./terminalsStatus.ts";
import { FolderGlyph, SearchGlyph } from "./terminalsIcons.tsx";
import { StatusDot } from "./StatusDot.tsx";

function sameLocations(a: readonly TerminalLocation[], b: readonly TerminalLocation[]): boolean {
  return a.length === b.length && a.every((l, i) => l.key === b[i]?.key && l.ownerKey === b[i]?.ownerKey && l.machineName === b[i]?.machineName);
}

export function TerminalLauncher({ variant, running, localName, onOpenTerminal, onOpenLocation, titled = true }: {
  readonly variant: "pane" | "popover";
  readonly running: readonly TerminalItem[];
  readonly localName: string;
  readonly onOpenTerminal: (item: TerminalItem) => void;
  readonly onOpenLocation: (location: TerminalLocation) => void;
  /** The pane variant's own heading; the empty well has its own and leaves it off. */
  readonly titled?: boolean;
}) {
  const t = useWebT();
  const [query, setQuery] = useState("");
  const list = useRef<HTMLDivElement | null>(null);
  const locations = useCardsSelector((s) => terminalLocations(s.state.cards, (key) => {
    const nodeId = threadKeyParts(key)?.nodeId ?? null;
    return nodeId === null ? { id: "local", name: localName } : { id: nodeId, name: s.state.cards[key]?.machine?.name || nodeId };
  }), sameLocations);
  const shownRunning = variant === "pane" ? running.filter((item) => matchesQuery(item, query)) : [];
  const [choice, setChoice] = useState<MachineRef | null>();
  const { resolved, rows } = useExecutionMachine(choice);
  const [choosing, setChoosing] = useState(false);
  const blocked = executionMachineBlocksStart(resolved);
  const machine = resolved.kind === "remote" ? resolved : null;
  const preferred = { machineId: machine?.nodeId ?? "local", machineName: machine?.name ?? localName };
  const groups = groupLocations(locations, query, blocked ? undefined : preferred);
  // Pending has no trustworthy destination. Once known, the person may explicitly
  // open a folder on another machine, never one on the unavailable target.
  const folderBlocked = (id: string) => resolved.kind === "pending" ||
    (resolved.kind === "unavailable" && resolved.nodeId === id);
  const startThread = () => {
    const intent = { intent: "explicit", machine: machine ? { nodeId: machine.nodeId, name: machine.name } : null } as const;
    beginNewThreadDraft(intent);
    currentPalettePort()?.openNewThread(intent);
  };
  const multiMachine = new Set(locations.map((l) => l.machineId)).size > 1;
  const nothing = shownRunning.length === 0 && groups.length === 0;
  const move = (event: ReactKeyboardEvent, delta: 1 | -1) => {
    const items = [...(list.current?.querySelectorAll<HTMLButtonElement>("[data-launcher-item]:enabled") ?? [])];
    if (items.length === 0) return;
    event.preventDefault();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    items[at < 0 ? (delta === 1 ? 0 : items.length - 1) : (at + delta + items.length) % items.length]?.focus();
  };
  return (
    <div className="goat-terminals-launcher" data-terminals-launcher={variant} onKeyDown={(event) => {
      if (isImeComposingEvent(event) || event.target instanceof HTMLSelectElement) return;
      if (event.key === "ArrowDown") move(event, 1);
      else if (event.key === "ArrowUp") move(event, -1);
    }}>
      <div className="goat-terminals-launcher-head">
        {variant === "popover" ? <div className="goat-terminals-launcher-caption">{t("terminals.new.title")}</div>
          : titled ? <h2 className="goat-terminals-launcher-title"><TerminalGlyph size={16} />{t("terminals.launcher.title")}</h2> : null}
        <label className="goat-terminals-search">
          <SearchGlyph />
          <input
            type="search"
            autoFocus
            data-launcher-search=""
            aria-label={t("terminals.launcher.search")}
            placeholder={t("terminals.launcher.search")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (isImeComposingEvent(event) || event.key !== "Enter") return;
              event.preventDefault();
              if (blocked || groups[0]?.machineId !== preferred.machineId) return;
              if (groups[0].locations.length > 0) list.current?.querySelector<HTMLButtonElement>("[data-launcher-location]")?.click();
            }}
          />
        </label>
        {blocked && <ExecutionMachineNotice resolved={resolved} onLocal={() => setChoice(null)} onChoose={() => setChoosing(true)} />}
        {blocked && choosing && <select autoFocus aria-label={t("app.executionMachine.choose")} style={{ maxWidth: "100%", background: "var(--surface-well)", color: "var(--fg-primary)" }}
          value="" onChange={event => {
            const row = rows.find(item => item.key === event.currentTarget.value && item.available);
            if (row) { setChoice(row.machine); setChoosing(false); }
          }}>
          <option value="" disabled>{t("app.executionMachine.choose")}</option>
          {rows.map(row => <option key={row.key} value={row.key} disabled={!row.available}>{row.name}</option>)}
        </select>}
      </div>
      <div className="goat-terminals-launcher-list" ref={list}>
        {shownRunning.length > 0 ? (
          <section aria-label={t("terminals.launcher.running")}>
            <div className="goat-terminals-section-label">{t("terminals.launcher.running")}</div>
            {shownRunning.map((item) => (
              <button key={item.key} type="button" className="goat-terminals-launcher-item" data-launcher-item="" data-launcher-terminal={item.ref.terminalId} onClick={() => onOpenTerminal(item)}>
                <StatusDot status={item.status} />
                <span className="goat-terminals-launcher-name">{item.title}</span>
                <span className="goat-terminals-launcher-meta">{multiMachine ? item.machineName + " · " + item.folder : item.folder}</span>
              </button>
            ))}
          </section>
        ) : null}
        {groups.length > 0 ? (
          <section aria-label={t("terminals.launcher.folders")}>
            {variant === "pane" ? <div className="goat-terminals-section-label">{t("terminals.launcher.folders")}</div> : null}
            {groups.map((group) => (
              <div key={group.machineId} data-launcher-machine={group.machineId}>
                <div className="goat-terminals-machine-label">{group.machineName}
                  {!blocked && group.machineId === preferred.machineId && <span className="goat-terminals-default">{t("app.executionMachine.default")}</span>}
                </div>
                {group.locations.length === 0 && <div className="goat-terminals-launcher-empty">
                  {t("app.executionMachine.empty", { machine: group.machineName })}{" "}
                  <button type="button" data-launcher-item="" className="goat-machine-action" onClick={startThread}>{t("app.executionMachine.newThread", { machine: group.machineName })}</button>
                </div>}
                {group.locations.map((location) => (
                  <button key={location.key} type="button" className="goat-terminals-launcher-item" data-launcher-item="" data-launcher-location={location.cwd}
                    disabled={folderBlocked(group.machineId)} onClick={() => onOpenLocation(location)}>
                    <FolderGlyph />
                    <span className="goat-terminals-launcher-name">{location.cwd.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || location.cwd}</span>
                    <span className="goat-terminals-launcher-meta">{location.cwd}</span>
                  </button>
                ))}
              </div>
            ))}
          </section>
        ) : null}
        {nothing ? <p className="goat-terminals-launcher-empty">{locations.length === 0 && running.length === 0 ? t("terminals.launcher.noFolders") : t("terminals.launcher.noMatch")}</p> : null}
      </div>
    </div>
  );
}
