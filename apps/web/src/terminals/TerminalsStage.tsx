// The Terminals workspace's stage (lane T2): a quiet tab strip over split panes of terminals, nothing else in the main
// well (no chat timeline, no composer, no drawer). Every tab stays mounted; inactive tabs and the siblings of a zoomed
// pane are display: none + inert, never unmounted, so a terminal keeps its scrollback and attach while it is out of
// view. Each terminal pane is GOAT's own MuxTerminalPane (the embedded libghostty surface) inside the multiplexer's
// lifecycle chrome (spawning, reconnecting, exited, offline, new output), with a 28px header and the Fit pill.
import "../i18n/groups/terminals.ts";
import "../mux/mux.css";
import "./terminals.css";
import { useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import type { MuxNode, MuxPaneNode, MuxSplitNode, TerminalHostReach } from "@goat2/client";
import { HintTooltip } from "../HintTooltip.tsx";
import { MuxTerminalPane } from "../surfaces.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { CloseGlyph, PencilGlyph } from "../mux/muxIcons.tsx";
import { TerminalHeaderExtras, TerminalPaneChrome } from "../mux/TerminalPaneChrome.tsx";
import { terminalsChordLabel, zoomSlot, type TerminalsChord } from "./terminalsKeys.ts";
import { FitPill } from "./FitPill.tsx";
import type { TerminalItem } from "./terminalItems.ts";
import { StatusDot } from "./StatusDot.tsx";
import { ChatGlyph, PlusGlyph, SplitDownGlyph, SplitRightGlyph, ZoomGlyph } from "./terminalsIcons.tsx";
import { canSplit, paneOf, panesOf, refOfContent, type TerminalRef, type TerminalsTab, type TerminalsWorkspaceState } from "./terminalsWorkspace.ts";

export interface StageActions {
  readonly activateTab: (tabId: string) => void;
  readonly newTab: () => void;
  readonly closeTab: (tabId: string) => void;
  readonly renameTab: (tabId: string, title: string | null) => void;
  readonly focusPane: (tabId: string, paneId: string) => void;
  readonly toggleZoom: (tabId: string, paneId?: string) => void;
  readonly resize: (tabId: string, splitId: string, weights: readonly [number, number]) => void;
  readonly split: (tabId: string, paneId: string, direction: "right" | "down") => void;
  readonly closePane: (tabId: string, paneId: string) => void;
  readonly restart: (ref: TerminalRef) => void;
  readonly retry: (ref: TerminalRef) => void;
  readonly renameTerminal: (ref: TerminalRef, title: string | null) => void;
  readonly openChat: (ref: TerminalRef) => void;
}

export interface StageProps {
  readonly workspace: TerminalsWorkspaceState;
  readonly platform: string;
  readonly itemOf: (ref: TerminalRef) => TerminalItem | null;
  readonly reachOf: (ref: TerminalRef) => TerminalHostReach;
  readonly machineNameOf: (ref: TerminalRef) => string;
  readonly actions: StageActions;
  readonly launcher: () => ReactNode;
  readonly empty: ReactNode;
}

function containsPane(node: MuxNode, paneId: string): boolean {
  return node.type === "pane" ? node.id === paneId : containsPane(node.children[0], paneId) || containsPane(node.children[1], paneId);
}

export function tabTitle(tab: TerminalsTab, itemOf: StageProps["itemOf"], untitled: string): string {
  if (tab.title) return tab.title;
  const focused = paneOf(tab.layout, tab.layout.focusedPaneId);
  const ref = focused ? refOfContent(focused.content) : null;
  return (ref ? itemOf(ref)?.title : null) ?? untitled;
}

/** A pane's title with its pencil rename (sticky title; empty resets), as the Threads multiplexer's pane header. */
function PaneTitle({ title, onRename }: { readonly title: string; readonly onRename: (value: string | null) => void }) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  const done = (value: string | null | undefined) => { if (value !== undefined) onRename(value); setRenaming(false); };
  if (renaming) {
    return (
      <input
        className="goat-mux-term-rename"
        aria-label={t("mux.terminal.renameInput")}
        defaultValue={title}
        autoFocus
        data-terminal-rename=""
        onKeyDown={(event) => {
          if (isImeComposingEvent(event)) return;
          if (event.key === "Enter") done(event.currentTarget.value.trim() || null);
          else if (event.key === "Escape") { consumeEscape(event); done(undefined); }
        }}
        onBlur={(event) => done(event.currentTarget.value.trim() || null)}
      />
    );
  }
  return (
    <>
      <span className="goat-mux-pane-title">{title}</span>
      <button type="button" className="goat-mux-icon-button" aria-label={t("mux.terminal.rename")} data-terminal-rename-button="" onClick={() => setRenaming(true)}><PencilGlyph /></button>
    </>
  );
}

function TabButton({ tab, active, title, actions, closeLabel }: { readonly tab: TerminalsTab; readonly active: boolean; readonly title: string; readonly actions: StageActions; readonly closeLabel: string }) {
  const t = useWebT();
  const [editing, setEditing] = useState(false);
  const done = (value: string | null | undefined) => { if (value !== undefined) actions.renameTab(tab.id, value); setEditing(false); };
  return (
    <div className="goat-terminals-tab" data-terminals-tab={tab.id} data-terminals-active={active ? "true" : "false"}>
      {editing ? (
        <input
          className="goat-terminals-rename goat-terminals-tab-rename"
          aria-label={t("terminals.tabs.renameInput")}
          defaultValue={tab.title ?? ""}
          placeholder={title}
          autoFocus
          onKeyDown={(event) => {
            if (isImeComposingEvent(event)) return;
            if (event.key === "Enter") done(event.currentTarget.value.trim() || null);
            else if (event.key === "Escape") { consumeEscape(event); done(undefined); }
          }}
          onBlur={(event) => done(event.currentTarget.value.trim() || null)}
        />
      ) : (
        <button type="button" role="tab" aria-selected={active} className="goat-terminals-tab-button" onClick={() => actions.activateTab(tab.id)} onDoubleClick={() => setEditing(true)}>
          <span className="goat-terminals-tab-title">{title}</span>
        </button>
      )}
      <button type="button" className="goat-terminals-tab-close" aria-label={closeLabel} data-terminals-tab-close="" onClick={() => actions.closeTab(tab.id)}><CloseGlyph size={10} /></button>
    </div>
  );
}

function Divider({ split, tabId, actions, hidden }: { readonly split: MuxSplitNode; readonly tabId: string; readonly actions: StageActions; readonly hidden: boolean }) {
  const t = useWebT();
  const [dragging, setDragging] = useState(false);
  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    const container = event.currentTarget.parentElement;
    if (event.button !== 0 || !container) return;
    event.preventDefault();
    const target = event.currentTarget;
    target.setPointerCapture?.(event.pointerId);
    setDragging(true);
    const box = container.getBoundingClientRect();
    const horizontal = split.direction === "horizontal";
    const move = (e: PointerEvent) => {
      const share = horizontal ? (e.clientX - box.left) / box.width : (e.clientY - box.top) / box.height;
      actions.resize(tabId, split.id, [share * 100, 100 - share * 100]);
    };
    const up = () => {
      setDragging(false);
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  };
  return (
    <div
      className="goat-mux-divider"
      role="separator"
      aria-orientation={split.direction === "horizontal" ? "vertical" : "horizontal"}
      aria-label={t("mux.pane.divider")}
      aria-valuenow={Math.round(split.weights[0])}
      data-terminals-divider={split.id}
      data-dragging={dragging ? "true" : "false"}
      style={hidden ? { display: "none" } : undefined}
      onPointerDown={onPointerDown}
      onDoubleClick={() => actions.resize(tabId, split.id, [50, 50])}
    />
  );
}

interface NodeProps {
  readonly node: MuxNode;
  readonly tab: TerminalsTab;
  readonly stage: StageProps;
  readonly hidden: boolean;
}

/** Same element tree whether or not a pane is zoomed: the zoom changes only display and inert (zero unmount). */
function NodeView({ node, tab, stage, hidden }: NodeProps) {
  const solo = tab.layout.maximizedPaneId;
  if (node.type === "pane") return <PaneView pane={node} tab={tab} stage={stage} hidden={hidden || (solo !== null && solo !== node.id)} />;
  const [first, second] = node.children;
  const showFirst = solo === null || containsPane(first, solo);
  const showSecond = solo === null || containsPane(second, solo);
  const both = showFirst && showSecond;
  const cell = (show: boolean, weight: number) => ({ display: show ? "flex" : "none", flexGrow: both ? weight : 1 });
  return (
    <div className="goat-mux-split" data-terminals-split={node.id} data-direction={node.direction}>
      <div className="goat-mux-cell" style={cell(showFirst, node.weights[0])} inert={!showFirst || undefined}>
        <NodeView node={first} tab={tab} stage={stage} hidden={hidden || !showFirst} />
      </div>
      <Divider split={node} tabId={tab.id} actions={stage.actions} hidden={!both} />
      <div className="goat-mux-cell" style={cell(showSecond, node.weights[1])} inert={!showSecond || undefined}>
        <NodeView node={second} tab={tab} stage={stage} hidden={hidden || !showSecond} />
      </div>
    </div>
  );
}

function PaneView({ pane, tab, stage, hidden }: { readonly pane: MuxPaneNode; readonly tab: TerminalsTab; readonly stage: StageProps; readonly hidden: boolean }) {
  const t = useWebT();
  const body = useRef<HTMLDivElement | null>(null);
  const { actions, platform } = stage;
  const focused = tab.layout.focusedPaneId === pane.id;
  const ref = refOfContent(pane.content);
  const item = ref ? stage.itemOf(ref) : null;
  const zoomed = tab.layout.maximizedPaneId === pane.id;
  const pill = zoomed ? zoomSlot(panesOf(tab.layout.root).map((p) => p.id), tab.layout.maximizedPaneId) : null;
  const multi = panesOf(tab.layout.root).length > 1;
  const roomy = canSplit(tab);
  const label = (key: WebTranslationKey, chord: TerminalsChord) => t(key, { shortcut: terminalsChordLabel(chord, platform) });
  const iconButton = (name: string, labelText: string, onClick: () => void, glyph: ReactNode, disabled = false) => (
    <HintTooltip label={labelText} side="bottom">
      <button type="button" className="goat-mux-icon-button" aria-label={labelText} data-terminals-pane-action={name} aria-disabled={disabled ? "true" : undefined} onClick={() => { if (!disabled) onClick(); }}>{glyph}</button>
    </HintTooltip>
  );
  const title = ref ? item?.title ?? t("mux.pane.terminal") : t("terminals.launcher.title");
  const machine = ref ? stage.machineNameOf(ref) : "";
  return (
    <section
      className="goat-terminals-pane"
      data-terminals-pane={pane.id}
      data-terminals-pane-kind={ref ? "terminal" : "launcher"}
      // The multiplexer's marker: v1's drawer split/new/close chords stand down inside this pane (PersistentThreadTerminals).
      data-mux-pane-kind={ref ? "terminal" : undefined}
      data-focused={focused ? "true" : "false"}
      aria-label={title}
      inert={hidden || undefined}
      style={hidden ? { display: "none" } : undefined}
      onPointerDownCapture={() => { if (!focused) actions.focusPane(tab.id, pane.id); }}
      onFocusCapture={() => { if (!focused) actions.focusPane(tab.id, pane.id); }}
    >
      <header className="goat-terminals-pane-header">
        {item ? <StatusDot status={item.status} /> : null}
        {ref ? <PaneTitle title={title} onRename={(value) => actions.renameTerminal(ref, value)} /> : <span className="goat-mux-pane-title">{title}</span>}
        {item ? (
          <HintTooltip label={machine + " · " + item.cwd} side="bottom">
            <span className="goat-terminals-pane-location">{item.folder}</span>
          </HintTooltip>
        ) : null}
        {ref && ref.machineId !== "local" ? <span className="goat-terminals-machine-chip" data-terminals-machine-chip="">{machine}</span> : null}
        {ref ? <TerminalHeaderExtras threadId={ref.threadKey} terminalId={ref.terminalId} /> : null}
        {pill ? <span className="goat-mux-zoom-pill" data-terminals-zoom-pill="">{t("mux.pane.zoomed", { index: pill.index, total: pill.total, shortcut: terminalsChordLabel("zoom", platform) })}</span> : null}
        <span className="goat-terminals-pane-actions">
          {ref ? iconButton("chat", t("chat.openChat"), () => actions.openChat(ref), <ChatGlyph />) : null}
          {ref ? iconButton("split-right", label("terminals.pane.splitRight", "splitRight"), () => actions.split(tab.id, pane.id, "right"), <SplitRightGlyph />, !roomy) : null}
          {ref ? iconButton("split-down", label("terminals.pane.splitDown", "splitDown"), () => actions.split(tab.id, pane.id, "down"), <SplitDownGlyph />, !roomy) : null}
          {multi ? iconButton("zoom", label(zoomed ? "terminals.pane.unzoom" : "terminals.pane.zoom", "zoom"), () => actions.toggleZoom(tab.id, pane.id), <ZoomGlyph zoomed={zoomed} />) : null}
          {iconButton("close", label("mux.terminal.close", "closePane"), () => actions.closePane(tab.id, pane.id), <CloseGlyph />)}
        </span>
      </header>
      <div className="goat-terminals-pane-body" ref={body} data-terminals-pane-body="">
        {ref ? (
          <>
            <TerminalPaneChrome
              threadId={ref.threadKey}
              terminalId={ref.terminalId}
              reach={stage.reachOf(ref)}
              machineName={machine}
              closeShortcut={terminalsChordLabel("closePane", platform)}
              notice={null}
              actions={{
                onCancel: () => actions.closePane(tab.id, pane.id),
                onClose: () => actions.closePane(tab.id, pane.id),
                onRetry: () => actions.retry(ref),
                onRestart: () => actions.restart(ref),
                onAttachLastLines: null,
                onDismissNotice: () => {},
              }}
            >
              <MuxTerminalPane standalone threadId={ref.threadKey} terminalId={ref.terminalId} cwd={ref.cwd} visible={!hidden} />
            </TerminalPaneChrome>
            <FitPill threadId={ref.threadKey} terminalId={ref.terminalId} bodyRef={body} />
          </>
        ) : stage.launcher()}
      </div>
    </section>
  );
}

export function TerminalsStage(props: StageProps) {
  const t = useWebT();
  const { workspace, actions } = props;
  const untitled = t("terminals.tabs.untitled");
  return (
    <div className="goat-terminals-stage" data-terminals-stage="">
      {workspace.tabs.length > 0 ? (
        <div className="goat-terminals-tabbar">
          <div className="goat-terminals-tabs" role="tablist" aria-label={t("terminals.tabs.aria")}>
            {workspace.tabs.map((tab) => {
              const title = tabTitle(tab, props.itemOf, untitled);
              return <TabButton key={tab.id} tab={tab} active={tab.id === workspace.activeTabId} title={title} actions={actions} closeLabel={t("terminals.tabs.close", { title })} />;
            })}
          </div>
          <HintTooltip label={t("terminals.tabs.new")} side="bottom">
            <button type="button" className="goat-mux-icon-button" aria-label={t("terminals.tabs.new")} data-terminals-new-tab="" onClick={actions.newTab}><PlusGlyph /></button>
          </HintTooltip>
        </div>
      ) : null}
      <div className="goat-terminals-panels">
        {workspace.tabs.length === 0 ? props.empty : workspace.tabs.map((tab) => {
          const active = tab.id === workspace.activeTabId;
          return (
            <div key={tab.id} className="goat-terminals-tabpanel" role="tabpanel" data-terminals-tabpanel={tab.id} inert={!active || undefined} style={active ? undefined : { display: "none" }}>
              <NodeView node={tab.layout.root} tab={tab} stage={props} hidden={!active} />
            </div>
          );
        })}
      </div>
    </div>
  );
}
