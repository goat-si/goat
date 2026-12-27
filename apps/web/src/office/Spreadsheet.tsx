// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import "~/i18n/groups/office";
import type { ScopedThreadRef } from "@goat2/contracts";
import type { CellAddr, Selection } from "@betteroffice/xlsx/headless";
import { useState, useSyncExternalStore } from "react";
import { FileSurfaceLoading, FileSurfaceNotice } from "~/components/files/fileSurfaceChrome";
import { useWebT } from "~/timeline/webI18n";
import { isImeComposingEvent } from "~/ui-state/ime";
import type { WorkbookView } from "./officePreviewProtocol";
import { columnName, lastCell } from "./sheet-cells";
import type { SheetLayout } from "./sheet-protocol";
import {
  createSpreadsheetGridController,
  type SpreadsheetGridController,
  type SpreadsheetGridSnapshot,
} from "./spreadsheetGridController";
import { createSpreadsheetSession, type SpreadsheetClient } from "./spreadsheetSession";

export default function Spreadsheet(props: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly view: WorkbookView;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}) {
  const t = useWebT();
  const [session] = useState(() =>
    createSpreadsheetSession({
      bytes: props.bytes,
      pack: props.pack,
      view: props.view,
      onDetails: props.onDetails,
      onError: props.onError,
    }),
  );
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);

  if (!snapshot.opened) return <FileSurfaceLoading />;
  const opened = snapshot.opened;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {snapshot.error ? <FileSurfaceNotice>{snapshot.error}</FileSurfaceNotice> : null}
      <SpreadsheetGrid
        key={`${opened.layout.info.activeSheet}:${opened.generation}`}
        engine={opened.engine}
        layout={opened.layout}
        initialCell={opened.target}
        initialSelection={opened.selection}
        threadRef={props.threadRef}
        onRecordSelection={session.recordSelection}
        onScrollerElement={session.setScrollerElement}
        onNavigate={session.navigateByName}
      />
      <div
        role="tablist"
        aria-label={t("office.sheet.tabsLabel")}
        className="flex h-9 shrink-0 items-center gap-1 overflow-x-auto border-t border-border px-2"
        onKeyDown={(event) => {
          if (
            event.altKey ||
            event.ctrlKey ||
            event.metaKey ||
            event.shiftKey ||
            isImeComposingEvent(event)
          ) {
            return;
          }
          const buttons = event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]');
          const current = Array.from(buttons).findIndex((button) => button === event.target);
          const next =
            event.key === "ArrowRight"
              ? (current + 1) % opened.tabs.length
              : event.key === "ArrowLeft"
                ? (current + opened.tabs.length - 1) % opened.tabs.length
                : event.key === "Home"
                  ? 0
                  : event.key === "End"
                    ? opened.tabs.length - 1
                    : -1;
          if (next < 0) return;
          event.preventDefault();
          const tab = opened.tabs[next];
          if (tab) session.show(tab.index);
          buttons[next]?.focus();
        }}
      >
        {opened.tabs.map((tab) => (
          <button
            key={tab.index}
            type="button"
            role="tab"
            aria-selected={tab.index === opened.layout.info.activeSheet}
            tabIndex={tab.index === opened.layout.info.activeSheet ? 0 : -1}
            onClick={() => session.show(tab.index)}
            className="goat-office-sheet-tab shrink-0 rounded-md px-2.5 text-xs"
          >
            {tab.name}
          </button>
        ))}
      </div>
    </div>
  );
}

function SpreadsheetGrid(props: {
  readonly engine: SpreadsheetClient;
  readonly layout: SheetLayout;
  readonly initialCell: CellAddr | undefined;
  readonly initialSelection: Selection | undefined;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onRecordSelection: (sheet: number, selection: Selection) => void;
  readonly onScrollerElement: (el: HTMLDivElement | null) => void;
  readonly onNavigate: (sheet: string, cell: CellAddr) => void;
}) {
  const [controller] = useState(() =>
    createSpreadsheetGridController({
      engine: props.engine,
      layout: props.layout,
      initialCell: props.initialCell,
      initialSelection: props.initialSelection,
      threadRef: props.threadRef,
      onRecordSelection: props.onRecordSelection,
      onScrollerElement: props.onScrollerElement,
      onNavigate: props.onNavigate,
    }),
  );
  const snapshot = useSyncExternalStore(controller.subscribe, controller.snapshot);

  return (
    <SpreadsheetGridSurface
      layout={props.layout}
      snapshot={snapshot}
      attachScroller={controller.attachScroller}
      attachCanvas={controller.attachCanvas}
      attachSpacer={controller.attachSpacer}
      attachColumnBand={controller.attachColumnBand}
      attachRowBand={controller.attachRowBand}
    />
  );
}

function SpreadsheetGridSurface(props: {
  readonly layout: SheetLayout;
  readonly snapshot: SpreadsheetGridSnapshot;
  readonly attachScroller: SpreadsheetGridController["attachScroller"];
  readonly attachCanvas: SpreadsheetGridController["attachCanvas"];
  readonly attachSpacer: SpreadsheetGridController["attachSpacer"];
  readonly attachColumnBand: SpreadsheetGridController["attachColumnBand"];
  readonly attachRowBand: SpreadsheetGridController["attachRowBand"];
}) {
  const {
    layout,
    snapshot,
    attachScroller,
    attachCanvas,
    attachSpacer,
    attachColumnBand,
    attachRowBand,
  } = props;

  return (
    <div className="relative flex min-h-0 flex-1">
      <div
        ref={attachScroller}
        dir="ltr"
        tabIndex={0}
        aria-keyshortcuts="Space Shift+Space"
        role="grid"
        aria-label={layout.info.sheetNames[layout.info.activeSheet]}
        data-sheet={layout.info.activeSheet}
        aria-readonly="true"
        aria-multiselectable="true"
        aria-rowcount={lastCell.row + 1}
        aria-colcount={lastCell.col + 1}
        aria-activedescendant={`office-cell-${snapshot.active.row}-${snapshot.active.col}`}
        className="goat-office-sheet-grid relative min-h-0 min-w-0 flex-1 select-none overflow-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <div
          ref={attachSpacer}
          aria-hidden="true"
          className="pointer-events-none absolute left-0 top-0"
        />
        <div aria-hidden="true" className="sticky left-0 top-0 h-0 w-0">
          <canvas ref={attachCanvas} className="absolute left-0 top-0 block" />
          <div ref={attachColumnBand} className="goat-office-sheet-col-band absolute" />
          <div ref={attachRowBand} className="goat-office-sheet-row-band absolute" />
        </div>
        <div className="sr-only">
          {[...new Set(snapshot.reader.map((cell) => cell.row))].map((row) => (
            <div key={row} role="row" aria-rowindex={row + 1}>
              {snapshot.reader
                .filter((cell) => cell.row === row)
                .map((cell) => (
                  <span
                    key={cell.col}
                    role="gridcell"
                    id={`office-cell-${cell.row}-${cell.col}`}
                    aria-colindex={cell.col + 1}
                    aria-label={`${columnName(cell.col)}${cell.row + 1}`}
                  >
                    {cell.text}
                  </span>
                ))}
            </div>
          ))}
        </div>
      </div>
      {snapshot.notice ? (
        <div
          role="status"
          className="goat-office-sheet-notice absolute rounded-md bg-background p-2 text-xs text-foreground shadow-md"
        >
          {snapshot.notice}
        </div>
      ) : null}
    </div>
  );
}
