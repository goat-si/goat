// TERMINALS (Part 7 P1-26, MUX-2): the sidebar drawer under Priority, behind the SidebarSplit handle (snap-fold to a
// 28px bar under 76px, open again from 96px, at least 112px). A drag only rewrites --sidebar-terminals-height on the
// drawer element (no React commit); the release commits and persists it. Rows group under machine headers when more
// than one machine has terminals; quiet ones fold into "Idle terminals" (MUX-3 §3.4 classifyTerminalRow), those of
// offline machines into "Offline machines". A row whose terminal needs the person shows a dot. Every row is an
// embedded libghostty-vt terminal of a thread: a click opens it, a drag puts it in a pane.
import { useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { terminalRuntimeOf, useTerminalRuntimeRevision, type MuxTerminalRow } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { useMinuteNow } from "./minuteNow.ts";
import { beginMuxDrag } from "./muxDrag.ts";
import { ChevronGlyph, TerminalGlyph } from "./muxIcons.tsx";
import {
  dragSidebarSplit,
  parseSidebarSplit,
  serializeSidebarSplit,
  SIDEBAR_TERMINALS_HEIGHT_VAR,
  SIDEBAR_TERMINALS_SPLIT_KEY,
  sidebarSplitHeight,
  toggleSidebarSplit,
  type SidebarSplitState,
} from "./sidebarSplit.ts";
import type { MuxEntity } from "./spaces.ts";
import { classifyTerminalRow } from "./terminalRows.ts";
import "./mux.css";

export interface TerminalMachine {
  readonly id: string;
  readonly name: string;
  readonly offline: boolean;
}

export interface TerminalGroups {
  readonly hosts: ReadonlyArray<{ readonly machine: TerminalMachine; readonly rows: ReadonlyArray<MuxTerminalRow> }>;
  readonly idle: ReadonlyArray<MuxTerminalRow>;
  readonly offline: ReadonlyArray<MuxTerminalRow>;
}

/** Groups rows by the classifier (offline, idle, active); active ones by machine. */
export function groupTerminalRows(
  rows: ReadonlyArray<MuxTerminalRow>,
  machineOf: (threadId: string) => TerminalMachine,
  classify: (row: MuxTerminalRow, machine: TerminalMachine) => "active" | "idle" | "offline",
): TerminalGroups {
  const hosts = new Map<string, { machine: TerminalMachine; rows: MuxTerminalRow[] }>();
  const idle: MuxTerminalRow[] = [];
  const offline: MuxTerminalRow[] = [];
  for (const row of rows) {
    const machine = machineOf(row.threadId);
    const group = classify(row, machine);
    if (group === "offline") offline.push(row);
    else if (group === "idle") idle.push(row);
    else {
      const host = hosts.get(machine.id) ?? { machine, rows: [] };
      host.rows.push(row);
      hosts.set(machine.id, host);
    }
  }
  return { hosts: [...hosts.values()], idle, offline };
}

function readSplit(): SidebarSplitState {
  try {
    return parseSidebarSplit(typeof window === "undefined" ? null : window.localStorage.getItem(SIDEBAR_TERMINALS_SPLIT_KEY));
  } catch {
    return parseSidebarSplit(null);
  }
}

function writeSplit(state: SidebarSplitState): void {
  try {
    window.localStorage.setItem(SIDEBAR_TERMINALS_SPLIT_KEY, serializeSidebarSplit(state));
  } catch {
    // Storage unavailable: the split still works for this window.
  }
}

export function terminalEntityOf(row: MuxTerminalRow, machine: TerminalMachine): Extract<MuxEntity, { kind: "terminal" }> {
  return { kind: "terminal", threadKey: row.threadId, terminalId: row.terminalId, machineId: machine.id, cwd: row.cwd || "~" };
}

export function SidebarTerminals({ rows, openInActiveSpace, machineOf, threadTitle, terminalTitle, onOpenTerminal, quickTerminalShortcut }: {
  /** Listed terminals of the threads this window knows (useMuxTerminalRows, read once by the thread screen). */
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  /** Terminals that are panes of the active Space ("threadId\nterminalId"): never folded as idle. */
  readonly openInActiveSpace: ReadonlySet<string>;
  readonly machineOf: (threadId: string) => TerminalMachine;
  readonly threadTitle: (threadId: string) => string;
  readonly terminalTitle: (row: MuxTerminalRow) => string;
  readonly onOpenTerminal: (entity: Extract<MuxEntity, { kind: "terminal" }>) => void;
  readonly quickTerminalShortcut: string;
}) {
  const t = useWebT();
  const [split, setSplit] = useState<SidebarSplitState>(readSplit);
  const [idleOpen, setIdleOpen] = useState(false);
  const [offlineOpen, setOfflineOpen] = useState(false);
  const dock = useRef<HTMLElement | null>(null);
  useTerminalRuntimeRevision();
  const now = useMinuteNow();
  const groups = groupTerminalRows(rows, machineOf, (r, machine) => classifyTerminalRow({ ...terminalRuntimeOf(r.threadId, r.terminalId), live: r.live }, {
    machineOffline: machine.offline, now, openInActiveSpace: openInActiveSpace.has(r.threadId + "\n" + r.terminalId),
  }));
  const commit = (next: SidebarSplitState) => {
    setSplit(next);
    writeSplit(next);
  };
  const onHandleDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    const element = dock.current;
    if (event.button !== 0 || !element) return;
    event.preventDefault();
    const handle = event.currentTarget;
    handle.setPointerCapture?.(event.pointerId);
    const bottom = element.getBoundingClientRect().bottom;
    const room = (element.parentElement?.getBoundingClientRect().height ?? 600) * 0.7;
    let state = split;
    const move = (e: PointerEvent) => {
      state = dragSidebarSplit(state, bottom - e.clientY, room);
      element.style.setProperty(SIDEBAR_TERMINALS_HEIGHT_VAR, sidebarSplitHeight(state) + "px");
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      commit(state);
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };
  const multiHost = groups.hosts.length > 1;
  const row = (r: MuxTerminalRow) => {
    const machine = machineOf(r.threadId);
    const entity = terminalEntityOf(r, machine);
    const label = terminalTitle(r);
    const needsYou = terminalRuntimeOf(r.threadId, r.terminalId).needsYou !== null;
    return (
      <button
        key={r.threadId + "/" + r.terminalId}
        type="button"
        className="goat-mux-row"
        data-terminal-row={r.terminalId}
        data-terminal-needs-you={needsYou ? "true" : undefined}
        onClick={() => onOpenTerminal(entity)}
        onPointerDown={(event) => beginMuxDrag(event.nativeEvent, { entity, sourcePaneId: null, label })}
      >
        <TerminalGlyph size={14} />
        <span className="goat-mux-row-label">{label}</span>
        {needsYou ? <span className="goat-mux-needs-you" role="img" aria-label={t("mux.needsYou.badge")} /> : null}
        <span className="goat-mux-row-meta">{r.live ? threadTitle(r.threadId) : t("mux.terminals.exited")}</span>
      </button>
    );
  };
  const fold = (open: boolean, toggle: () => void, label: string, list: ReadonlyArray<MuxTerminalRow>, marker: string) => list.length === 0 ? null : (
    <>
      <button type="button" className="goat-mux-fold" aria-expanded={open} data-terminals-fold={marker} onClick={toggle}>
        <ChevronGlyph open={open} />
        <span>{label}</span>
      </button>
      {open ? list.map(row) : null}
    </>
  );
  return (
    <section
      ref={dock}
      className="goat-mux-terminals"
      data-sidebar-terminals=""
      data-folded={split.folded ? "true" : "false"}
      aria-label={t("mux.terminals.title")}
      style={{ [SIDEBAR_TERMINALS_HEIGHT_VAR as string]: sidebarSplitHeight(split) + "px" }}
    >
      <div className="goat-mux-terminals-handle" role="separator" aria-orientation="horizontal" aria-label={t("mux.terminals.split")} data-sidebar-split="" onPointerDown={onHandleDown} />
      <button type="button" className="goat-mux-terminals-bar" aria-expanded={!split.folded} onClick={() => commit(toggleSidebarSplit(split))}>
        <ChevronGlyph open={!split.folded} />
        <span>{t("mux.terminals.count", { count: rows.length })}</span>
      </button>
      {split.folded ? null : (
        <div className="goat-mux-terminals-list">
          {rows.length === 0 ? <p className="goat-mux-empty">{t("mux.terminals.empty", { shortcut: quickTerminalShortcut })}</p> : null}
          {groups.hosts.map(({ machine, rows: hostRows }) => (
            <div key={machine.id} data-terminals-host={machine.id}>
              {multiHost ? <div className="goat-mux-host-header">{machine.name}</div> : null}
              {hostRows.map(row)}
            </div>
          ))}
          {fold(idleOpen, () => setIdleOpen((v) => !v), t("mux.terminals.idle", { count: groups.idle.length }), groups.idle, "idle")}
          {fold(offlineOpen, () => setOfflineOpen((v) => !v), t("mux.terminals.offline", { count: groups.offline.length }), groups.offline, "offline")}
        </div>
      )}
    </section>
  );
}

