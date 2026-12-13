// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import "~/i18n/groups/office";
import type { ScopedThreadRef } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import {
  cellAtPoint,
  extendTo,
  hyperlinkAtCell,
  normalizeRange,
  parseHyperlinkLocation,
  safeExternalHyperlink,
  selectionAt,
  selectionKeyReducer,
  type CellAddr,
  type Selection,
} from "@betteroffice/xlsx/headless";
import { openLinkFor } from "~/browser/useOpenLink";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import { observeResize } from "~/lib/observeResize";
import { webT } from "~/timeline/webI18n";
import { isImeComposingEvent } from "~/ui-state/ime";
import { externalUrl } from "./links";
import {
  contains,
  coverMerges,
  extendSelection,
  lastCell,
  selectCell,
  settleMerges,
  skipHidden,
} from "./sheet-cells";
import {
  headerHeight,
  paintCells,
  paintHeaders,
  paintSelection,
  shiftGrid,
  type Painted,
} from "./sheet-paint";
import type { SheetFrameRequest, SheetLayout } from "./sheet-protocol";
import { bufferedViewport, cachedViewport, retainCachedViewport } from "./sheet-viewport";
import type { SpreadsheetClient } from "./spreadsheetSession";
import { SupersededError } from "./worker-rpc";

const isSupersededError = Schema.is(SupersededError);

export interface SpreadsheetReaderCell {
  readonly row: number;
  readonly col: number;
  readonly text: string;
}

export interface SpreadsheetGridSnapshot {
  readonly notice: string;
  readonly reader: readonly SpreadsheetReaderCell[];
  readonly active: { readonly row: number; readonly col: number };
}

export interface SpreadsheetGridController {
  subscribe(listener: () => void): () => void;
  snapshot(): SpreadsheetGridSnapshot;
  attachScroller(el: HTMLDivElement | null): (() => void) | undefined;
  attachCanvas(el: HTMLCanvasElement | null): (() => void) | undefined;
  attachSpacer(el: HTMLDivElement | null): (() => void) | undefined;
  attachColumnBand(el: HTMLDivElement | null): (() => void) | undefined;
  attachRowBand(el: HTMLDivElement | null): (() => void) | undefined;
}

export function createSpreadsheetGridController(deps: {
  readonly engine: SpreadsheetClient;
  readonly layout: SheetLayout;
  readonly initialCell: CellAddr | undefined;
  readonly initialSelection: Selection | undefined;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onRecordSelection: (sheet: number, selection: Selection) => void;
  readonly onScrollerElement: (el: HTMLDivElement | null) => void;
  readonly onNavigate: (sheet: string, cell: CellAddr) => void;
}): SpreadsheetGridController {
  let snapshot: SpreadsheetGridSnapshot = {
    notice: "",
    reader: [],
    active: { row: 0, col: 0 },
  };
  const listeners = new Set<() => void>();
  const publish = (next: SpreadsheetGridSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };
  const setNotice = (notice: string) => {
    if (snapshot.notice === notice) return;
    publish({ ...snapshot, notice });
  };

  let root: HTMLDivElement | null = null;
  let target: HTMLCanvasElement | null = null;
  let space: HTMLDivElement | null = null;
  let columns: HTMLDivElement | null = null;
  let rows: HTMLDivElement | null = null;
  let activeCleanup: (() => void) | null = null;

  const stopEngine = () => {
    activeCleanup?.();
    activeCleanup = null;
  };

  const maybeStartEngine = () => {
    if (activeCleanup || !root || !target || !space || !columns || !rows) return;
    const scroller = root;
    const canvas = target;
    const spacer = space;
    const columnHeaderBand = columns;
    const rowHeaderBand = rows;
    const context = canvas.getContext("2d");
    if (!context) return;

    const controller = new AbortController();
    const layout = deps.layout;
    const engine = deps.engine;
    let info = layout.info;
    let chartWidth = layout.chartWidth;
    let chartHeight = layout.chartHeight;
    const sheet = info.activeSheet;
    const frozen = { rows: info.frozenRows, cols: info.frozenCols };
    const headers = { width: 44, height: headerHeight };
    let selection: Selection =
      deps.initialSelection ?? selectionAt(deps.initialCell ?? { row: 0, col: 0 });
    let painted: Painted | undefined;
    let grid: ReturnType<typeof shiftGrid> | undefined;
    let raf = 0;
    let requested = "";
    let sent = 0;
    let received = 0;
    let drag = false;
    let resizing:
      | {
          axis: "row" | "column";
          pointerId: number;
          index: number;
          start: number;
          edge: number;
          delta: number;
        }
      | undefined;
    let resizingPending = false;
    let header: "row" | "column" | "all" | undefined;
    let pressed: { row: number; col: number } | undefined;
    let end: { x: number; y: number } | undefined;
    let left = info.initialScrollX;
    let top = info.initialScrollY;
    let drawn = { x: left, y: top };
    let reachX = 0;
    let reachY = 0;
    let readController: AbortController | undefined;
    let revealController: AbortController | undefined;

    const range = () => coverMerges(normalizeRange(selection), layout.merges);
    const at = (cell: { row: number; col: number }) =>
      selectCell(cell, layout.merges, layout.hidden);
    const extend = (from: Selection, cell: CellAddr) => extendSelection(from, cell, layout.merges);

    const schedule = () => {
      if (raf || controller.signal.aborted) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        paint();
      });
    };

    const resizeArea = () => {
      const width = Math.min(
        (end?.x ?? Infinity) + (painted?.frame.frozen.width ?? 0),
        Math.max(info.contentWidth, chartWidth, reachX, left + scroller.clientWidth) +
          scroller.clientWidth,
      );
      const height = Math.min(
        (end?.y ?? Infinity) + (painted?.frame.frozen.height ?? 0),
        Math.max(info.contentHeight, chartHeight, reachY, top + scroller.clientHeight) +
          scroller.clientHeight,
      );
      spacer.style.width = `${headers.width + width}px`;
      spacer.style.height = `${headers.height + height}px`;
    };

    const paint = () => {
      const ratio = window.devicePixelRatio || 1;
      const width = scroller.clientWidth;
      const height = scroller.clientHeight;
      const size = { width: width - headers.width, height: height - headers.height };
      if (size.width <= 0 || size.height <= 0) return;
      columnHeaderBand.style.width = `${size.width}px`;
      rowHeaderBand.style.height = `${size.height}px`;
      left = scroller.scrollLeft;
      top = scroller.scrollTop;
      resizeArea();
      const viewport = { x: left, y: top, ...size };
      drawn = painted ? cachedViewport(painted.frame.viewport, viewport) : viewport;
      const input: SheetFrameRequest = {
        sheet,
        x: left,
        y: top,
        ...size,
        ratio,
        offset: { x: 0, y: 0 },
        wider: bufferedViewport(viewport),
      };
      const key = JSON.stringify(input);
      const needsFrame =
        !painted ||
        requested === "" ||
        drawn.x !== left ||
        drawn.y !== top ||
        painted.request.width !== size.width ||
        painted.request.height !== size.height ||
        painted.request.ratio !== ratio;
      if (needsFrame && key !== requested) {
        requested = key;
        sent += 1;
        const order = sent;
        void engine
          .call("frame", input, { key: "frame", signal: controller.signal })
          .then((reply) => {
            if (order < received || controller.signal.aborted) {
              reply?.bitmap.close();
              return;
            }
            received = order;
            if (!reply) {
              if (requested === key) requested = "";
              setNotice(webT("office.sheet.drawAreaFailed"));
              return;
            }
            if (
              painted &&
              retainCachedViewport(painted.frame.viewport, reply.viewport, {
                x: scroller.scrollLeft,
                y: scroller.scrollTop,
                width: scroller.clientWidth - headers.width,
                height: scroller.clientHeight - headers.height,
              })
            ) {
              reply.bitmap.close();
              if (requested === key) requested = JSON.stringify(painted.request);
              return;
            }
            setNotice("");
            painted?.frame.bitmap.close();
            painted = { request: input, frame: reply };
            end = reply.end;
            schedule();
          })
          .catch((cause: unknown) => {
            if (!isSupersededError(cause) && !controller.signal.aborted) {
              if (requested === key) requested = "";
              setNotice(webT("office.sheet.drawFailed"));
            }
          });
      }
      if (
        canvas.width !== Math.round(width * ratio) ||
        canvas.height !== Math.round(height * ratio)
      ) {
        canvas.width = Math.round(width * ratio);
        canvas.height = Math.round(height * ratio);
        canvas.style.width = `${width}px`;
        canvas.style.height = `${height}px`;
      }
      if (!painted) {
        context.fillStyle = "#fff";
        context.fillRect(0, 0, canvas.width, canvas.height);
        return;
      }
      paintCells(context, painted, { ratio, headers, ...drawn, ...size });
      grid =
        painted.frame.grid &&
        shiftGrid(painted.frame.grid, frozen, painted.frame.frozen, {
          x: painted.frame.viewport.x - drawn.x,
          y: painted.frame.viewport.y - drawn.y,
        });
      if (!grid) return;
      const anchor = selection.anchor;
      paintSelection(context, {
        grid,
        ratio,
        headers,
        ...size,
        range: range(),
        active: coverMerges(
          { top: anchor.row, left: anchor.col, bottom: anchor.row, right: anchor.col },
          layout.merges,
        ),
      });
      paintHeaders(context, { grid, ratio, headers, width, height, selected: range() });
      if (resizing) {
        const edge = resizing.edge + resizing.delta;
        context.save();
        context.setTransform(ratio, 0, 0, ratio, 0, 0);
        context.strokeStyle = "#217346";
        context.lineWidth = 1;
        context.setLineDash([4, 3]);
        context.beginPath();
        if (resizing.axis === "column") {
          context.moveTo(edge + headers.width, 0);
          context.lineTo(edge + headers.width, height);
        } else {
          context.moveTo(0, edge + headers.height);
          context.lineTo(width, edge + headers.height);
        }
        context.stroke();
        context.restore();
      }
    };

    const read = () => {
      deps.onRecordSelection(sheet, selection);
      const focus = selection.focus;
      if (snapshot.active.row !== focus.row || snapshot.active.col !== focus.col) {
        publish({ ...snapshot, active: { row: focus.row, col: focus.col } });
      }
      readController?.abort();
      readController = new AbortController();
      const topRow = Math.max(0, focus.row - 5);
      const leftCol = Math.max(0, focus.col - 3);
      const readRange = {
        top: topRow,
        left: leftCol,
        bottom: Math.min(lastCell.row, topRow + 10),
        right: Math.min(lastCell.col, leftCol + 6),
      };
      void engine
        .call("cells", { sheet, range: readRange }, { key: "reader", signal: readController.signal })
        .then((cellRows) => {
          if (controller.signal.aborted) return;
          const reader: SpreadsheetReaderCell[] = cellRows.flatMap((row, r) =>
            row.map((text, c) => ({ row: topRow + r, col: leftCol + c, text })),
          );
          publish({ ...snapshot, reader });
        })
        .catch(() => undefined);
    };

    const select = (next: Selection) => {
      revealController?.abort();
      selection = next;
      read();
      schedule();
    };

    const reveal = () => {
      const cell = selection.focus;
      const revealing = new AbortController();
      revealController = revealing;
      void engine
        .call("position", { sheet, cell }, { key: "position", signal: revealing.signal })
        .then((position) => {
          if (!position || revealing.signal.aborted) return;
          const panes = painted?.frame.frozen ?? { width: 0, height: 0 };
          const place = (start: number, next: number, current: number, visible: number) =>
            start < current ? start : next > current + visible ? next - visible : current;
          const x =
            cell.col < info.frozenCols
              ? left
              : place(
                  position.start.x,
                  position.next.x,
                  left,
                  scroller.clientWidth - headers.width - panes.width,
                );
          const y =
            cell.row < info.frozenRows
              ? top
              : place(
                  position.start.y,
                  position.next.y,
                  top,
                  scroller.clientHeight - headers.height - panes.height,
                );
          reachX = Math.max(reachX, x + scroller.clientWidth);
          reachY = Math.max(reachY, y + scroller.clientHeight);
          resizeArea();
          scroller.scrollTo({ left: Math.max(0, x), top: Math.max(0, y) });
          schedule();
        })
        .catch(() => undefined);
    };

    const hit = (event: PointerEvent) => {
      if (!grid) return;
      const rect = canvas.getBoundingClientRect();
      const x = event.clientX - rect.left - headers.width;
      const y = event.clientY - rect.top - headers.height;
      const frame = painted?.frame;
      if (
        frame &&
        ((x >= frame.frozen.width && x < frame.frozen.width + frame.viewport.x - drawn.x) ||
          (y >= frame.frozen.height && y < frame.frozen.height + frame.viewport.y - drawn.y))
      ) {
        return;
      }
      const cell = cellAtPoint(
        grid,
        Math.max(0, Math.min(x, scroller.clientWidth - headers.width - 1)),
        Math.max(0, Math.min(y, scroller.clientHeight - headers.height - 1)),
      );
      return cell ? { cell, x, y } : undefined;
    };

    const resizeHit = (event: PointerEvent) => {
      if (!grid || resizingPending) return;
      const rect = canvas.getBoundingClientRect();
      const x = event.clientX - rect.left - headers.width;
      const y = event.clientY - rect.top - headers.height;
      const axis: "row" | "column" | undefined =
        x >= 0 && y < 0 ? "column" : y >= 0 && x < 0 ? "row" : undefined;
      if (!axis) return;
      const offsets = axis === "column" ? grid.colOffsets : grid.rowOffsets;
      const indices = axis === "column" ? grid.colIndices : grid.rowIndices;
      const start = axis === "column" ? grid.startCol : grid.startRow;
      const point = axis === "column" ? x : y;
      for (let i = 1; i < offsets.length; i += 1) {
        const edge = offsets[i];
        const prev = offsets[i - 1];
        if (edge === undefined || prev === undefined) continue;
        const size = edge - prev;
        if (edge > 0 && size > 0 && Math.abs(point - edge) <= 4) {
          return {
            axis,
            pointerId: event.pointerId,
            index: indices?.[i - 1] ?? start + i - 1,
            start: axis === "column" ? event.clientX : event.clientY,
            delta: 0,
            edge,
          };
        }
      }
      return undefined;
    };

    const pointerDown = (event: PointerEvent) => {
      if (event.button !== 0 || resizingPending || resizing) return;
      const rect = canvas.getBoundingClientRect();
      if (
        event.clientX >= rect.left + scroller.clientWidth ||
        event.clientY >= rect.top + scroller.clientHeight
      ) {
        return;
      }
      const track = resizeHit(event);
      if (track) {
        event.preventDefault();
        scroller.focus({ preventScroll: true });
        scroller.setPointerCapture(event.pointerId);
        resizing = track;
        pressed = undefined;
        schedule();
        return;
      }
      const found = hit(event);
      if (!found) return;
      scroller.focus({ preventScroll: true });
      scroller.setPointerCapture(event.pointerId);
      drag = true;
      header = found.x < 0 ? (found.y < 0 ? "all" : "row") : found.y < 0 ? "column" : undefined;
      pressed = header || event.shiftKey ? undefined : found.cell;
      if (found.x < 0 && found.y < 0) {
        select({ anchor: { row: lastCell.row, col: lastCell.col }, focus: { row: 0, col: 0 } });
      } else if (found.x < 0) {
        select({
          anchor: { row: found.cell.row, col: lastCell.col },
          focus: { row: found.cell.row, col: 0 },
        });
      } else if (found.y < 0) {
        select({
          anchor: { row: lastCell.row, col: found.cell.col },
          focus: { row: 0, col: found.cell.col },
        });
      } else {
        select(event.shiftKey ? extend(selection, found.cell) : at(found.cell));
      }
    };

    const pointerMove = (event: PointerEvent) => {
      if (resizing) {
        if (event.pointerId !== resizing.pointerId) return;
        const point = resizing.axis === "column" ? event.clientX : event.clientY;
        resizing.delta = Math.round(point - resizing.start);
        schedule();
        return;
      }
      const hovered = resizeHit(event);
      scroller.style.cursor = hovered
        ? hovered.axis === "column"
          ? "col-resize"
          : "row-resize"
        : "";
      if (!drag) return;
      const found = hit(event);
      if (found && header !== "all") {
        select(
          (header ? extendTo : extend)(selection, {
            row: header === "column" ? 0 : found.cell.row,
            col: header === "row" ? 0 : found.cell.col,
          }),
        );
      }
    };

    const pointerUp = (event: PointerEvent) => {
      if (resizing) {
        if (event.pointerId !== resizing.pointerId) return;
        const track = resizing;
        resizing = undefined;
        scroller.style.cursor = "";
        scroller.releasePointerCapture(event.pointerId);
        schedule();
        if (track.delta === 0) return;
        resizingPending = true;
        setNotice(webT("office.sheet.resizing"));
        void engine
          .call(
            "resize",
            { sheet, axis: track.axis, index: track.index, delta: track.delta },
            { signal: controller.signal },
          )
          .then((nextLayout) => {
            if (controller.signal.aborted) return;
            info = nextLayout.info;
            chartWidth = nextLayout.chartWidth;
            chartHeight = nextLayout.chartHeight;
            painted?.frame.bitmap.close();
            painted = undefined;
            grid = undefined;
            sent += 1;
            received = sent;
            requested = "";
            end = undefined;
            schedule();
          })
          .catch(() => {
            if (!controller.signal.aborted) setNotice(webT("office.sheet.resizeFailed"));
          })
          .finally(() => {
            resizingPending = false;
          });
        return;
      }
      drag = false;
      const start = pressed;
      pressed = undefined;
      const found = hit(event);
      if (!found || !start || found.cell.row !== start.row || found.cell.col !== start.col) return;
      const merge = layout.merges.find((item) => contains(item, found.cell));
      const cell = merge ? { row: merge.top, col: merge.left } : found.cell;
      const list = painted?.frame;
      if (!list) return;
      const link = hyperlinkAtCell(
        { width: 0, height: 0, commands: [], hyperlinks: [...list.hyperlinks] },
        cell.row,
        cell.col,
      );
      if (!link) return;
      const url = safeExternalHyperlink(link);
      const safe = url && externalUrl(url);
      if (safe) {
        void openLinkFor(deps.threadRef, safe, {
          event: { metaKey: event.metaKey, ctrlKey: event.ctrlKey, button: event.button },
        }).catch((cause: unknown) => console.error(cause));
        return;
      }
      const internal =
        link.location && parseHyperlinkLocation(link.location, info.sheetNames[sheet] ?? "");
      if (!internal) return;
      if (internal.sheetName.toLowerCase() !== (info.sheetNames[sheet] ?? "").toLowerCase()) {
        deps.onNavigate(internal.sheetName, { row: internal.row, col: internal.col });
      } else {
        select(at({ row: internal.row, col: internal.col }));
        reveal();
      }
    };

    const copy = () => {
      const used = layout.used;
      const selected = range();
      const clipped = {
        ...selected,
        bottom: Math.min(selected.bottom, Math.max(selected.top, used?.bottom ?? 0)),
        right: Math.min(selected.right, Math.max(selected.left, used?.right ?? 0)),
      };
      if ((clipped.bottom - clipped.top + 1) * (clipped.right - clipped.left + 1) > 200_000) {
        setNotice(webT("office.sheet.copyTooLarge"));
        return;
      }
      void engine
        .call("copy", { sheet, range: clipped }, { signal: controller.signal })
        .then((text) => {
          if (text === undefined) throw new Error("No cells");
          return writeTextToClipboard(text);
        })
        .catch(() => {
          if (!controller.signal.aborted) setNotice(webT("office.sheet.copyFailed"));
        });
    };

    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && (resizing || event.repeat)) {
        event.preventDefault();
        event.stopPropagation();
        if (!resizing) return;
        scroller.releasePointerCapture(resizing.pointerId);
        resizing = undefined;
        scroller.style.cursor = "";
        schedule();
        return;
      }
      if (event.key === "Tab" || event.altKey || isImeComposingEvent(event)) return;
      const command = event.ctrlKey || event.metaKey;
      if (command && !event.shiftKey && event.key.toLowerCase() === "c") {
        event.preventDefault();
        copy();
        return;
      }
      const action = selectionKeyReducer(selection, event, {
        rows: Math.max((layout.used?.bottom ?? 0) + 1, selection.focus.row + 1),
        cols: Math.max((layout.used?.right ?? 0) + 1, selection.focus.col + 1),
        rowsPerPage: Math.max(1, Math.floor((scroller.clientHeight - headerHeight) / 20)),
      });
      if (action.type !== "move") return;
      event.preventDefault();
      select(
        skipHidden(
          selection.focus,
          settleMerges(selection, action.selection, layout.merges, layout.hidden, !command),
          layout.hidden,
          layout.merges,
        ),
      );
      reveal();
    };

    const cancel = (event: PointerEvent) => {
      if (resizing && event.pointerId !== resizing.pointerId) return;
      drag = false;
      pressed = undefined;
      resizing = undefined;
      scroller.style.cursor = "";
      schedule();
    };

    const leave = () => {
      if (!drag && !resizing) scroller.style.cursor = "";
    };

    scroller.addEventListener("scroll", schedule);
    scroller.addEventListener("keydown", key);
    scroller.addEventListener("pointerdown", pointerDown);
    scroller.addEventListener("pointermove", pointerMove);
    scroller.addEventListener("pointerup", pointerUp);
    scroller.addEventListener("pointercancel", cancel);
    scroller.addEventListener("lostpointercapture", cancel);
    scroller.addEventListener("pointerleave", leave);
    const unobserve = observeResize(scroller, schedule);
    window.addEventListener("resize", schedule);
    resizeArea();
    scroller.scrollTo({ left, top });
    if (deps.initialCell) {
      selection = at(deps.initialCell);
      reveal();
    }
    read();
    schedule();

    activeCleanup = () => {
      controller.abort();
      readController?.abort();
      revealController?.abort();
      cancelAnimationFrame(raf);
      unobserve();
      window.removeEventListener("resize", schedule);
      painted?.frame.bitmap.close();
      scroller.removeEventListener("scroll", schedule);
      scroller.removeEventListener("keydown", key);
      scroller.removeEventListener("pointerdown", pointerDown);
      scroller.removeEventListener("pointermove", pointerMove);
      scroller.removeEventListener("pointerup", pointerUp);
      scroller.removeEventListener("pointercancel", cancel);
      scroller.removeEventListener("lostpointercapture", cancel);
      scroller.removeEventListener("pointerleave", leave);
    };
  };

  const attachScroller = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    root = el;
    deps.onScrollerElement(el);
    maybeStartEngine();
    return () => {
      stopEngine();
      if (root === el) {
        root = null;
        deps.onScrollerElement(null);
      }
    };
  };

  const attachCanvas = (el: HTMLCanvasElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    target = el;
    maybeStartEngine();
    return () => {
      stopEngine();
      if (target === el) target = null;
    };
  };

  const attachSpacer = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    space = el;
    maybeStartEngine();
    return () => {
      stopEngine();
      if (space === el) space = null;
    };
  };

  const attachColumnBand = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    columns = el;
    maybeStartEngine();
    return () => {
      stopEngine();
      if (columns === el) columns = null;
    };
  };

  const attachRowBand = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (el === null) return undefined;
    rows = el;
    maybeStartEngine();
    return () => {
      stopEngine();
      if (rows === el) rows = null;
    };
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          queueMicrotask(() => {
            if (listeners.size === 0) stopEngine();
          });
        }
      };
    },
    snapshot: () => snapshot,
    attachScroller,
    attachCanvas,
    attachSpacer,
    attachColumnBand,
    attachRowBand,
  };
}
