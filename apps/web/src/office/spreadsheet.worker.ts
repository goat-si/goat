// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
// Import fonts FIRST so configureFontCdn({ baseUrl: false }) runs before any engine module loads.
import "./fonts";
import { assertOfficePackIntact, prepareOfficePackFiles, useOfficePack } from "../office-pack/officePackFiles";
import {
  initWasm,
  openWorkbook,
  toTsv,
  type SheetInfo,
  type WorkbookHandle,
  type XlsxRangeTarget,
} from "@betteroffice/xlsx";
import type { CellRange } from "@betteroffice/xlsx/headless";
import type { WorkbookView } from "./officePreviewProtocol";
import {
  anchorRange,
  attempt,
  isSignedNumberDisplay,
  lastCell,
  parseRange,
  parseSpans,
} from "./sheet-cells";
import { sheetFonts } from "./sheet-fonts";
import { chartFonts, drawFrame, paintFrame } from "./sheet-frame";
import { frozenSize } from "./sheet-paint";
import type { SheetLayout, SheetMethods, SheetTab } from "./sheet-protocol";
import { maximumColumnWidth, maximumRowHeight, minimumTrackSize } from "./sheet-sizing";
import { serveWorker, Transfer } from "./worker-rpc";

type Opened = {
  readonly workbook: WorkbookHandle;
  info: SheetInfo;
  readonly ends: Map<string, { readonly x: number; readonly y: number } | undefined>;
  readonly surface: OffscreenCanvas;
  readonly view: WorkbookView;
};

type State = { opened: Opened | undefined };
const state: State = { opened: undefined };
const loadFonts = sheetFonts();

serveWorker<SheetMethods>({
  open: async (input) => {
    if (state.opened) throw new Error("The worker already holds a workbook");
    useOfficePack(input.pack);
    await prepareOfficePackFiles(["xlsx_wasm_bg.wasm"]);
    await initWasm(undefined, { png: true });
    const workbook = openWorkbook(new Uint8Array(input.bytes));
    const info = workbook.sheetInfo();

    state.opened = {
      workbook,
      info,
      ends: new Map(),
      surface: new OffscreenCanvas(1, 1),
      view: input.view,
    };

    const tabs = visibleTabs(workbook, info);
    const first = tabs.find((tab) => tab.index === info.activeSheet) ?? tabs[0];
    if (!first) return undefined;
    return { tabs, layout: show(state.opened, first.index) };
  },
  show: (input) => {
    const opened = required();
    const current = opened.info.activeSheet;
    const layoutResult = attempt(() => show(opened, input.sheet));
    if (layoutResult) return layoutResult;
    attempt(() => show(opened, current));
    throw new Error(`Sheet ${input.sheet} could not open`);
  },
  resize: (input) => {
    const opened = active(input.sheet);
    if (
      !Number.isInteger(input.index) ||
      input.index < 0 ||
      input.index > (input.axis === "row" ? lastCell.row : lastCell.col) ||
      !Number.isFinite(input.delta)
    ) {
      throw new Error("Invalid track resize");
    }
    const rect = opened.workbook.cellRect(
      input.sheet,
      input.axis === "row" ? input.index : 0,
      input.axis === "column" ? input.index : 0,
    );
    const column = input.axis === "column";
    const digitWidth = opened.view.digitWidth;
    const current = column ? rect.w : rect.h;
    const maximum = column ? maximumColumnWidth * digitWidth : maximumRowHeight;
    const target = current + input.delta;
    const size = Math.max(
      minimumTrackSize,
      Math.min(maximum, column ? Math.round(target) : target),
    );
    const operation = column
      ? { type: "setColWidth", sheet: input.sheet, col: input.index, width: size / digitWidth }
      : { type: "setRowHeight", sheet: input.sheet, row: input.index, height: size * 0.75 };
    opened.info = opened.workbook.applyOps([operation]).sheetInfo;
    opened.ends.clear();
    const { chartWidth, chartHeight } = layout(opened.workbook, input.sheet);
    return { info: opened.info, chartWidth, chartHeight };
  },
  frame: async (input) => {
    const opened = active(input.sheet);
    const frozen = { rows: opened.info.frozenRows, cols: opened.info.frozenCols };
    const viewport = { x: input.x, y: input.y, width: input.width, height: input.height };
    const frame = drawFrame(opened.workbook, viewport, frozen, input.wider);
    if (!frame) return undefined;

    const drawn = chartFonts(frame, opened.view.themeFonts);
    await loadFonts(drawn.tiles.map((tile) => tile.list));

    const surface = opened.surface;
    const width = Math.ceil(input.offset.x + drawn.viewport.width * input.ratio);
    const height = Math.ceil(input.offset.y + drawn.viewport.height * input.ratio);
    if (surface.width !== width) surface.width = width;
    if (surface.height !== height) surface.height = height;

    const context = surface.getContext("2d");
    if (!context) return undefined;
    paintFrame(context, drawn, { ratio: input.ratio, origin: input.offset });

    const bitmap = surface.transferToImageBitmap();
    const grid = drawn.list.grid;
    const panes = frozenSize(grid, frozen);

    return new Transfer(
      {
        bitmap,
        viewport: drawn.viewport,
        grid,
        hyperlinks: drawn.list.hyperlinks ?? [],
        frozen: panes,
        end: end(opened, input.sheet, panes),
      },
      [bitmap],
    );
  },
  position: (input) => {
    const workbook = required().workbook;
    const cell = input.cell;
    const start = attempt(() => workbook.cellPosition(input.sheet, cell.row, cell.col));
    const next = attempt(() =>
      workbook.cellPosition(
        input.sheet,
        Math.min(cell.row + 1, lastCell.row),
        Math.min(cell.col + 1, lastCell.col),
      ),
    );
    return start && next ? { start, next } : undefined;
  },
  cells: (input) => {
    const cells = read(required(), input.sheet, input.range);
    const range = input.range;
    return Array.from({ length: range.bottom - range.top + 1 }, (_, row) =>
      Array.from(
        { length: range.right - range.left + 1 },
        (_, col) => cells?.[row]?.[col]?.displayText ?? "",
      ),
    );
  },
  copy: (input) => {
    const cells = read(required(), input.sheet, input.range);
    if (!cells) return undefined;
    return toTsv(
      cells.map((row) =>
        row.map((cell) => ({
          input: cell.displayText,
          isFormula: cell.value.kind === "number" && isSignedNumberDisplay(cell.displayText),
        })),
      ),
    );
  },
}, assertOfficePackIntact);

function required() {
  if (!state.opened) throw new Error("The worker holds no workbook");
  return state.opened;
}

function active(sheet: number) {
  const opened = required();
  if (opened.info.activeSheet !== sheet) show(opened, sheet);
  return opened;
}

function show(opened: Opened, sheet: number): SheetLayout {
  opened.workbook.setActiveSheet(sheet);
  opened.info = opened.workbook.sheetInfo();
  return { info: opened.info, ...layout(opened.workbook, sheet) };
}

function layout(workbook: WorkbookHandle, sheet: number) {
  const result = attempt(() =>
    workbook.exportStructured({
      scope: [{ sheet, range: "A1:XFD1048576" }],
      maxCells: 1,
      includeDefinedNames: false,
    }),
  );

  const exported = result?.ok ? result.content.sheets[0] : undefined;
  const charts = (exported?.objects ?? [])
    .filter((object) => object.kind === "chart" && !object.hidden)
    .flatMap((object) => (object.anchor ? anchorRange(object.anchor) : []))
    .flatMap((range) => {
      const corner = attempt(() =>
        workbook.cellPosition(
          sheet,
          Math.min(range.bottom + 1, lastCell.row),
          Math.min(range.right + 1, lastCell.col),
        ),
      );
      return corner ? [corner] : [];
    });

  return {
    used: exported?.usedRange ? parseRange(exported.usedRange) : undefined,
    merges: (exported?.merges ?? []).flatMap((merge) => anchorRange(merge.anchor)),
    hidden: {
      rows: parseSpans(exported?.hiddenRows ?? [], "rows"),
      columns: parseSpans(exported?.hiddenColumns ?? [], "columns"),
    },
    chartWidth: Math.max(0, ...charts.map((corner) => corner.x)),
    chartHeight: Math.max(0, ...charts.map((corner) => corner.y)),
  };
}

function end(
  opened: Opened,
  sheet: number,
  frozen: { readonly width: number; readonly height: number },
) {
  const key = `${sheet}:${frozen.width}:${frozen.height}`;
  if (opened.ends.has(key)) return opened.ends.get(key);
  const measured = measureEnd(opened.workbook, sheet, frozen);
  opened.ends.set(key, measured);
  return measured;
}

function measureEnd(
  workbook: WorkbookHandle,
  sheet: number,
  frozen: { readonly width: number; readonly height: number },
) {
  const last = attempt(() => workbook.cellPosition(sheet, lastCell.row, lastCell.col));
  if (!last) return undefined;
  const grid = attempt(
    () =>
      workbook.displayList({
        x: last.x,
        y: last.y,
        width: frozen.width + 1,
        height: frozen.height + 1,
      }).grid,
  );
  const margin = 2;
  return {
    x:
      last.x +
      Math.max(0, (grid ? (grid.colOffsets[grid.colOffsets.length - 1] ?? 0) : 0) - frozen.width) -
      margin,
    y:
      last.y +
      Math.max(0, (grid ? (grid.rowOffsets[grid.rowOffsets.length - 1] ?? 0) : 0) - frozen.height) -
      margin,
  };
}

function read(opened: Opened, sheet: number, range: CellRange) {
  if ((range.bottom - range.top + 1) * (range.right - range.left + 1) > 200_000) return undefined;
  const sheetId = opened.info.sheetIds[sheet];
  if (sheetId === undefined) return undefined;
  const target: XlsxRangeTarget = {
    sheetId,
    range: {
      kind: "rowCol",
      start: { row: range.top, col: range.left },
      end: { row: range.bottom, col: range.right },
    },
  };
  const result = attempt(() => opened.workbook.readCells({ ranges: [target] }));
  return result?.ok ? result.ranges[0]?.cells : undefined;
}

function visibleTabs(workbook: WorkbookHandle, info: SheetInfo): SheetTab[] {
  const names = info.sheetNames;
  const result = attempt(() =>
    workbook.exportStructured({
      includeHiddenSheets: true,
      includeDefinedNames: false,
      scope: names.map((_, sheet) => ({ sheet, range: "A1" })),
    }),
  );
  const hidden = new Set(
    (result?.ok ? result.content.sheets : [])
      .filter((sheet) => sheet.visibility === "hidden" || sheet.visibility === "veryHidden")
      .flatMap((sheet) => (sheet.anchor.kind === "sheet" ? [sheet.anchor.sheet.index] : [])),
  );
  return names.flatMap((name, index) => (hidden.has(index) ? [] : [{ index, name }]));
}
