import { blend } from "./terminalColorBlend";
import {
  type GhosttyKeyboardLayoutMap,
  ghosttyConsumedMods,
  ghosttyKeyForEvent,
  ghosttyUnshiftedCodepoint,
  loadGhosttyKeyboardLayoutMap,
} from "./keyCodes";
import { KittyImages } from "./kittyImages";
import { colorOf, isPlainCode, PlainCells } from "./plainCells";
import { GhosttyRuntime } from "./runtime";
import { RENDER_DATA } from "./renderData";

const GHOSTTY_SUCCESS = 0;
const GHOSTTY_OUT_OF_SPACE = -3;
// The pinned ABI measures max_scrollback in bytes despite its header saying lines.
// Match Ghostty's default scrollback-limit. It stays below MAX_PAGE_HEAP_BYTES, so a full history leaves room for the
// screens, styles and links in this terminal's 192 MiB instance (runtime.ts).
const MAX_PAGE_HEAP_BYTES = 16 * 1024 * 1024;
const MAX_SCROLLBACK_BYTES = Math.min(10_000_000, MAX_PAGE_HEAP_BYTES);
// wasm32 GhosttyTerminalSelectionFormatOptions layout at the pinned libghostty-vt revision.
const SELECTION_FORMAT_OPTIONS_SIZE = 16;
const PALETTE_BYTES = 256 * 3;
const WRITE_SCRATCH_BYTES = 8_192;
const ENCODE_SCRATCH_BYTES = 256;
const KEY_TEXT_SCRATCH_BYTES = 16;
const KITTY_KEYBOARD_FLAGS_DATA = 8;
const KITTY_REPORT_EVENT_TYPES_FLAG = 2;

const ROW_DATA = {
  dirty: 1,
  raw: 2,
  cells: 3,
} as const;

const CELL_DATA = {
  raw: 1,
  style: 2,
  graphemesLength: 3,
  graphemes: 4,
  background: 5,
  foreground: 6,
  selected: 7,
} as const;

// Optional row_cells_get_multi colors must come last; an unset color stops the query.
const CELL_QUERY = {
  keys: 0,
  values: 20,
  graphemesLength: 40,
  selected: 44,
  background: 48,
  foreground: 52,
  written: 56,
  size: 60,
} as const;

const RAW_CELL_DATA = {
  wide: 3,
} as const;

export const GHOSTTY_CELL_WIDE = {
  narrow: 0,
  wide: 1,
  spacerTail: 2,
  spacerHead: 3,
} as const;

export interface GhosttyColor {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

export interface GhosttyTheme {
  readonly foreground: GhosttyColor;
  readonly background: GhosttyColor;
  readonly cursor: GhosttyColor;
  readonly palette?: readonly GhosttyColor[];
  readonly selectionBackground?: string;
}

export interface GhosttyCell {
  readonly text: string;
  readonly wide: number;
  readonly foreground: GhosttyColor;
  readonly background: GhosttyColor;
  readonly bold: boolean;
  readonly italic: boolean;
  readonly invisible: boolean;
  readonly strikethrough: boolean;
  readonly overline: boolean;
  readonly underline: boolean;
  readonly selected: boolean;
}

export interface GhosttyRow {
  readonly cells: readonly GhosttyCell[];
  readonly text: string;
  readonly isWrapContinuation: boolean;
  readonly wrapsToNext: boolean;
}

export interface GhosttySnapshot {
  readonly cols: number;
  readonly rows: number;
  readonly foreground: GhosttyColor;
  readonly background: GhosttyColor;
  readonly cursor: GhosttyColor;
  readonly cursorX: number;
  readonly cursorY: number;
  readonly cursorVisible: boolean;
  readonly cursorBlinking: boolean;
  readonly cursorStyle: number;
  readonly dirtyRows: ReadonlySet<number>;
  readonly rowData: readonly GhosttyRow[];
}

export interface GhosttySelectionRange {
  readonly viewport: {
    readonly start: { readonly x: number; readonly y: number };
    readonly end: { readonly x: number; readonly y: number };
  };
  readonly screen: {
    readonly start: { readonly x: number; readonly y: number };
    readonly end: { readonly x: number; readonly y: number };
  };
}

export interface GhosttyScrollbar {
  readonly total: number;
  readonly offset: number;
  readonly len: number;
}

export interface GhosttyPointInput {
  readonly x: number;
  readonly y: number;
  readonly tag?: 1 | 2;
}

export interface GhosttyMouseInput {
  readonly action: "press" | "release" | "motion";
  readonly button: number | null;
  readonly mods: number;
  readonly x: number;
  readonly y: number;
  readonly screenWidth: number;
  readonly screenHeight: number;
  readonly cellWidth: number;
  readonly cellHeight: number;
  readonly paddingLeft: number;
  readonly paddingRight: number;
  readonly paddingTop: number;
  readonly paddingBottom: number;
  readonly anyButtonPressed: boolean;
}

const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
const encoder = new TextEncoder();
const EMPTY_DIRTY_ROWS: ReadonlySet<number> = new Set();

function sameColor(left: GhosttyColor, right: GhosttyColor): boolean {
  return left.r === right.r && left.g === right.g && left.b === right.b;
}

function rgbOf(color: GhosttyColor): number {
  return (color.r << 16) | (color.g << 8) | color.b;
}

function readRgb(view: DataView, pointer: number): number {
  return (view.getUint8(pointer) << 16) | (view.getUint8(pointer + 1) << 8) | view.getUint8(pointer + 2);
}

/** Bounds String.fromCodePoint arguments for cells with enormous combining-mark sequences. */
export function ghosttyCellText(
  codepointView: DataView,
  graphemeLength: number,
  byteOffset = 0,
): string {
  if (graphemeLength === 1) return String.fromCodePoint(codepointView.getUint32(byteOffset, true));
  const CHUNK_SIZE = 4_096;
  const parts: string[] = [];
  for (let start = 0; start < graphemeLength; start += CHUNK_SIZE) {
    const count = Math.min(CHUNK_SIZE, graphemeLength - start);
    const codes = new Array<number>(count);
    for (let index = 0; index < count; index += 1) {
      codes[index] = codepointView.getUint32(byteOffset + (start + index) * 4, true);
    }
    parts.push(String.fromCodePoint(...codes));
  }
  return parts.join("");
}

export class GhosttyTerminalCore {
  private readonly runtime: GhosttyRuntime;
  private terminalSlot = 0;
  private terminal = 0;
  private renderStateSlot = 0;
  private renderState = 0;
  private rowIteratorSlot = 0;
  private rowCellsSlot = 0;
  private keyEncoderSlot = 0;
  private keyEncoder = 0;
  private keyEventSlot = 0;
  private keyEvent = 0;
  private mouseEncoderSlot = 0;
  private mouseEncoder = 0;
  private mouseEventSlot = 0;
  private mouseEvent = 0;
  private ptyWriterId = 0;
  private ptyWriter: ((data: string) => void) | null = null;
  private scratch = 0;
  private writtenSlot = 0;
  private writeScratch = 0;
  private writeScratchInUse = false;
  private encodeScratch = 0;
  private keyTextScratch = 0;
  private mouseSizeScratch = 0;
  private mousePositionScratch = 0;
  private scrollScratch = 0;
  private pointScratch = 0;
  private gridRefScratch = 0;
  private gridRefScratchEnd = 0;
  private coordinateScratch = 0;
  private selectionScratch = 0;
  private selectionFormatOptions = 0;
  private graphemes = 0;
  private graphemeCapacity = 0;
  private style = 0;
  private styleSize = 0;
  private styleInverseAt = 0;
  private styleFaintAt = 0;
  private styleBoldAt = 0;
  private styleItalicAt = 0;
  private styleInvisibleAt = 0;
  private styleStrikeAt = 0;
  private styleOverlineAt = 0;
  private styleUnderlineAt = 0;
  private cellQuery = 0;
  private scrollbar = 0;
  private rows: GhosttyRow[] = [];
  private readonly rowTextParts: string[] = [];
  private readonly plainCells = new PlainCells();
  private kittyImages: KittyImages | null = null;
  private disposed = false;
  private keyboardLayoutMap: GhosttyKeyboardLayoutMap | undefined;

  private constructor(runtime: GhosttyRuntime) {
    this.runtime = runtime;
    void loadGhosttyKeyboardLayoutMap().then((layoutMap) => {
      if (!this.disposed) this.keyboardLayoutMap = layoutMap;
    });
  }

  static async create(
    cols: number,
    rows: number,
    cellWidth: number,
    cellHeight: number,
    theme: GhosttyTheme,
    onPtyData: (data: string) => void,
  ): Promise<GhosttyTerminalCore> {
    const core = new GhosttyTerminalCore(await GhosttyRuntime.load());
    try {
      core.initialize(cols, rows, cellWidth, cellHeight, theme, onPtyData);
      return core;
    } catch (error) {
      core.dispose();
      throw error;
    }
  }

  private initialize(
    cols: number,
    rows: number,
    cellWidth: number,
    cellHeight: number,
    theme: GhosttyTheme,
    onPtyData: (data: string) => void,
  ): void {
    const optionsSize = this.runtime.layout("GhosttyTerminalOptions").size;
    const options = this.runtime.alloc(optionsSize);
    this.runtime.setField(options, "GhosttyTerminalOptions", "cols", cols);
    this.runtime.setField(options, "GhosttyTerminalOptions", "rows", rows);
    this.runtime.setField(
      options,
      "GhosttyTerminalOptions",
      "max_scrollback",
      MAX_SCROLLBACK_BYTES,
    );
    this.terminalSlot = this.runtime.allocOpaque();
    const terminalResult = this.runtime.call("ghostty_terminal_new", 0, this.terminalSlot, options);
    this.runtime.free(options, optionsSize);
    this.assertSuccess("ghostty_terminal_new", terminalResult);
    this.terminal = this.runtime.readPointer(this.terminalSlot);
    this.ptyWriter = onPtyData;
    this.ptyWriterId = this.runtime.attachPtyWriter(this.terminal, onPtyData);

    this.renderStateSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_render_state_new",
      this.runtime.call("ghostty_render_state_new", 0, this.renderStateSlot),
    );
    this.renderState = this.runtime.readPointer(this.renderStateSlot);

    this.rowIteratorSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_render_state_row_iterator_new",
      this.runtime.call("ghostty_render_state_row_iterator_new", 0, this.rowIteratorSlot),
    );
    this.rowCellsSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_render_state_row_cells_new",
      this.runtime.call("ghostty_render_state_row_cells_new", 0, this.rowCellsSlot),
    );

    this.keyEncoderSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_key_encoder_new",
      this.runtime.call("ghostty_key_encoder_new", 0, this.keyEncoderSlot),
    );
    this.keyEncoder = this.runtime.readPointer(this.keyEncoderSlot);
    this.keyEventSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_key_event_new",
      this.runtime.call("ghostty_key_event_new", 0, this.keyEventSlot),
    );
    this.keyEvent = this.runtime.readPointer(this.keyEventSlot);

    this.mouseEncoderSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_mouse_encoder_new",
      this.runtime.call("ghostty_mouse_encoder_new", 0, this.mouseEncoderSlot),
    );
    this.mouseEncoder = this.runtime.readPointer(this.mouseEncoderSlot);
    this.mouseEventSlot = this.runtime.allocOpaque();
    this.assertSuccess(
      "ghostty_mouse_event_new",
      this.runtime.call("ghostty_mouse_event_new", 0, this.mouseEventSlot),
    );
    this.mouseEvent = this.runtime.readPointer(this.mouseEventSlot);

    this.scratch = this.runtime.alloc(16);
    this.writtenSlot = this.runtime.call("ghostty_wasm_alloc_usize");
    if (this.writtenSlot === 0) throw new Error("libghostty-vt failed to allocate usize slot");
    this.writeScratch = this.runtime.allocUninitialized(WRITE_SCRATCH_BYTES);
    this.encodeScratch = this.runtime.allocUninitialized(ENCODE_SCRATCH_BYTES);
    this.keyTextScratch = this.runtime.allocUninitialized(KEY_TEXT_SCRATCH_BYTES);
    this.mouseSizeScratch = this.runtime.alloc(this.runtime.layout("GhosttyMouseEncoderSize").size);
    this.mousePositionScratch = this.runtime.alloc(this.runtime.layout("GhosttyMousePosition").size);
    this.scrollScratch = this.runtime.alloc(
      this.runtime.layout("GhosttyTerminalScrollViewport").size,
    );
    this.pointScratch = this.runtime.alloc(this.runtime.layout("GhosttyPoint").size);
    const gridRefSize = this.runtime.layout("GhosttyGridRef").size;
    this.gridRefScratch = this.runtime.alloc(gridRefSize);
    this.gridRefScratchEnd = this.runtime.alloc(gridRefSize);
    this.coordinateScratch = this.runtime.alloc(this.runtime.layout("GhosttyPointCoordinate").size);
    this.selectionScratch = this.runtime.alloc(this.runtime.layout("GhosttySelection").size);
    this.selectionFormatOptions = this.runtime.alloc(SELECTION_FORMAT_OPTIONS_SIZE);
    const formatView = this.runtime.memoryDataView();
    formatView.setUint32(this.selectionFormatOptions, SELECTION_FORMAT_OPTIONS_SIZE, true);
    formatView.setUint32(this.selectionFormatOptions + 4, 0, true);
    formatView.setUint8(this.selectionFormatOptions + 8, 1);
    formatView.setUint8(this.selectionFormatOptions + 9, 1);
    formatView.setUint32(this.selectionFormatOptions + 12, 0, true);
    const { size: styleSize, fields: styleFields } = this.runtime.layout("GhosttyStyle");
    this.style = this.runtime.alloc(styleSize);
    this.styleSize = styleSize;
    this.styleInverseAt = this.style + (styleFields.inverse?.offset ?? 0);
    this.styleFaintAt = this.style + (styleFields.faint?.offset ?? 0);
    this.styleBoldAt = this.style + (styleFields.bold?.offset ?? 0);
    this.styleItalicAt = this.style + (styleFields.italic?.offset ?? 0);
    this.styleInvisibleAt = this.style + (styleFields.invisible?.offset ?? 0);
    this.styleStrikeAt = this.style + (styleFields.strikethrough?.offset ?? 0);
    this.styleOverlineAt = this.style + (styleFields.overline?.offset ?? 0);
    this.styleUnderlineAt = this.style + (styleFields.underline?.offset ?? 0);
    this.runtime.setField(this.style, "GhosttyStyle", "size", styleSize);
    this.cellQuery = this.runtime.alloc(CELL_QUERY.size);
    const queryView = this.runtime.memoryDataView();
    const cellFields = [
      [CELL_DATA.style, this.style],
      [CELL_DATA.graphemesLength, this.cellQuery + CELL_QUERY.graphemesLength],
      [CELL_DATA.selected, this.cellQuery + CELL_QUERY.selected],
      [CELL_DATA.background, this.cellQuery + CELL_QUERY.background],
      [CELL_DATA.foreground, this.cellQuery + CELL_QUERY.foreground],
    ] as const;
    for (const [index, [key, pointer]] of cellFields.entries()) {
      queryView.setUint32(this.cellQuery + CELL_QUERY.keys + index * 4, key, true);
      queryView.setUint32(this.cellQuery + CELL_QUERY.values + index * 4, pointer, true);
    }
    this.scrollbar = this.runtime.alloc(this.runtime.layout("GhosttyTerminalScrollbar").size);
    this.kittyImages = new KittyImages(this.runtime, this.terminal);
    this.applyDefaultCursorBlink();
    this.setTheme(theme);
    this.resize(cols, rows, cellWidth, cellHeight);
  }

  /**
   * Everything goes through the scratch buffer, a piece at a time, so output never needs an allocation from an instance
   * whose memory is used up. A reply that writes again meanwhile gets a buffer of its own.
   */
  write(data: string | Uint8Array, onSynchronizedOutputEnd?: () => void): void {
    this.ensureActive();
    if (data.length === 0) return;
    const nested = this.writeScratchInUse;
    const pointer = nested ? this.runtime.allocUninitialized(WRITE_SCRATCH_BYTES) : this.writeScratch;
    this.writeScratchInUse = true;
    // An existing render deadline belongs to one group. Observe Ghostty before
    // the next escape can reopen it; Ghostty still parses OSC/DCS and split VT
    // sequences itself. Once that group ends, the remaining bytes can be batched.
    let synchronized = onSynchronizedOutputEnd !== undefined && this.isSynchronizedOutput();
    const send = (byteLength: number) => {
      for (let start = 0; start < byteLength;) {
        let end = byteLength;
        if (synchronized && start + 1 < byteLength) {
          const slice = this.runtime.memoryBytes().subarray(pointer, pointer + byteLength);
          const escapeAt = slice.indexOf(0x1b, start + 1);
          if (escapeAt !== -1) {
            end = escapeAt;
          }
        }
        this.runtime.call("ghostty_terminal_vt_write", this.terminal, pointer + start, end - start);
        start = end;
        if (synchronized && !this.isSynchronizedOutput()) {
          synchronized = false;
          onSynchronizedOutputEnd?.();
        }
      }
    };
    try {
      let rest = data;
      while (rest.length > 0) {
        const target = this.runtime.memoryBytes().subarray(pointer, pointer + WRITE_SCRATCH_BYTES);
        if (typeof rest === "string") {
          const { read, written } = encoder.encodeInto(rest, target);
          rest = rest.slice(read);
          send(written);
        } else {
          const piece = rest.subarray(0, WRITE_SCRATCH_BYTES);
          target.set(piece);
          rest = rest.subarray(piece.length);
          send(piece.length);
        }
      }
    } finally {
      if (nested) this.runtime.free(pointer, WRITE_SCRATCH_BYTES);
      else this.writeScratchInUse = false;
    }
  }

  resetAndWrite(data: string | Uint8Array): void {
    this.ensureActive();
    this.runtime.call("ghostty_terminal_reset", this.terminal);
    // RIS restores the built-in steady cursor; reapply the embedder default before replay.
    this.applyDefaultCursorBlink();
    this.rows = [];
    if (data.length === 0) return;
    const writer = this.ptyWriter;
    if (this.ptyWriterId !== 0) {
      this.runtime.detachPtyWriter(this.terminal, this.ptyWriterId);
      this.ptyWriterId = 0;
    }
    try {
      this.write(data);
    } finally {
      if (writer !== null && !this.disposed) {
        this.ptyWriterId = this.runtime.attachPtyWriter(this.terminal, writer);
      }
    }
  }

  resize(cols: number, rows: number, cellWidth: number, cellHeight: number): void {
    this.ensureActive();
    this.assertSuccess(
      "ghostty_terminal_resize",
      this.runtime.call(
        "ghostty_terminal_resize",
        this.terminal,
        Math.max(1, Math.min(65_535, cols)),
        Math.max(1, Math.min(65_535, rows)),
        Math.max(1, Math.round(cellWidth)),
        Math.max(1, Math.round(cellHeight)),
      ),
    );
  }

  // Option 23 sets blink on startup and DECSCUSR reset; explicit DECSCUSR or DEC mode 12 still wins.
  private applyDefaultCursorBlink(): void {
    this.runtime.memoryBytes()[this.scratch] = 1;
    this.runtime.call("ghostty_terminal_set", this.terminal, 23, this.scratch);
  }

  setTheme(theme: GhosttyTheme): void {
    this.ensureActive();
    const setRgb = (option: number, value: GhosttyColor) => {
      const bytes = this.runtime.memoryBytes();
      bytes[this.scratch] = value.r;
      bytes[this.scratch + 1] = value.g;
      bytes[this.scratch + 2] = value.b;
      this.runtime.call("ghostty_terminal_set", this.terminal, option, this.scratch);
    };
    setRgb(11, theme.foreground);
    setRgb(12, theme.background);
    setRgb(13, theme.cursor);
    if (theme.palette) this.setPalette(theme.palette);
  }

  private setPalette(colors: readonly GhosttyColor[]): void {
    const palette = this.runtime.allocUninitialized(PALETTE_BYTES);
    this.runtime.call("ghostty_terminal_get", this.terminal, 25, palette);
    const bytes = this.runtime.memoryBytes();
    const limit = Math.min(16, colors.length);
    for (let index = 0; index < limit; index += 1) {
      const color = colors[index];
      if (!color) continue;
      const offset = palette + index * 3;
      bytes[offset] = color.r;
      bytes[offset + 1] = color.g;
      bytes[offset + 2] = color.b;
    }
    this.runtime.call("ghostty_terminal_set", this.terminal, 14, palette);
    this.runtime.free(palette, PALETTE_BYTES);
  }

  scroll(deltaRows: number): void {
    this.ensureActive();
    const layout = this.runtime.layout("GhosttyTerminalScrollViewport");
    this.runtime.memoryBytes().fill(0, this.scrollScratch, this.scrollScratch + layout.size);
    this.runtime.setField(this.scrollScratch, "GhosttyTerminalScrollViewport", "tag", 2);
    const valueField = layout.fields.value;
    if (valueField) {
      this.runtime.memoryDataView().setInt32(this.scrollScratch + valueField.offset, deltaRows, true);
    }
    this.runtime.call("ghostty_terminal_scroll_viewport", this.terminal, this.scrollScratch);
  }

  scrollToBottom(): void {
    this.ensureActive();
    const layout = this.runtime.layout("GhosttyTerminalScrollViewport");
    this.runtime.memoryBytes().fill(0, this.scrollScratch, this.scrollScratch + layout.size);
    this.runtime.setField(this.scrollScratch, "GhosttyTerminalScrollViewport", "tag", 1);
    this.runtime.call("ghostty_terminal_scroll_viewport", this.terminal, this.scrollScratch);
  }

  isViewportActive(): boolean {
    this.ensureActive();
    this.runtime.memoryBytes()[this.scratch] = 0;
    return (
      this.runtime.call("ghostty_terminal_get", this.terminal, 32, this.scratch) ===
        GHOSTTY_SUCCESS && this.runtime.memoryBytes()[this.scratch] !== 0
    );
  }

  scrollbarState(): GhosttyScrollbar | null {
    this.ensureActive();
    const layout = this.runtime.layout("GhosttyTerminalScrollbar");
    this.runtime.memoryBytes().fill(0, this.scrollbar, this.scrollbar + layout.size);
    if (
      this.runtime.call("ghostty_terminal_get", this.terminal, 9, this.scrollbar) !==
      GHOSTTY_SUCCESS
    ) {
      return null;
    }
    return {
      total: this.runtime.readField(this.scrollbar, "GhosttyTerminalScrollbar", "total"),
      offset: this.runtime.readField(this.scrollbar, "GhosttyTerminalScrollbar", "offset"),
      len: this.runtime.readField(this.scrollbar, "GhosttyTerminalScrollbar", "len"),
    };
  }

  isMouseTracking(): boolean {
    this.ensureActive();
    this.runtime.memoryBytes()[this.scratch] = 0;
    return (
      this.runtime.call("ghostty_terminal_get", this.terminal, 11, this.scratch) ===
        GHOSTTY_SUCCESS && this.runtime.memoryBytes()[this.scratch] !== 0
    );
  }

  isKittyReleaseReporting(): boolean {
    this.ensureActive();
    this.runtime.memoryBytes()[this.scratch] = 0;
    return (
      this.runtime.call(
        "ghostty_terminal_get",
        this.terminal,
        KITTY_KEYBOARD_FLAGS_DATA,
        this.scratch,
      ) === GHOSTTY_SUCCESS &&
      ((this.runtime.memoryBytes()[this.scratch] ?? 0) & KITTY_REPORT_EVENT_TYPES_FLAG) !== 0
    );
  }

  isMouseAnyEventTracking(): boolean {
    this.ensureActive();
    return this.modeEnabled(1003);
  }

  isSynchronizedOutput(): boolean {
    this.ensureActive();
    return this.modeEnabled(2026);
  }

  endSynchronizedOutput(): void {
    this.ensureActive();
    this.assertSuccess(
      "ghostty_terminal_mode_set",
      this.runtime.call("ghostty_terminal_mode_set", this.terminal, 2026, 0),
    );
  }

  isAlternateScreen(): boolean {
    this.ensureActive();
    this.runtime.memoryDataView().setUint32(this.scratch, 0, true);
    return (
      this.runtime.call("ghostty_terminal_get", this.terminal, 6, this.scratch) ===
        GHOSTTY_SUCCESS && this.runtime.memoryDataView().getUint32(this.scratch, true) === 1
    );
  }

  isApplicationCursorKeys(): boolean {
    this.ensureActive();
    return this.modeEnabled(1);
  }

  encodeKey(event: KeyboardEvent, action: "press" | "release" = "press"): string {
    this.ensureActive();
    if (action === "release" && !this.isKittyReleaseReporting()) return "";
    this.runtime.call("ghostty_key_encoder_setopt_from_terminal", this.keyEncoder, this.terminal);
    this.runtime.call(
      "ghostty_key_event_set_action",
      this.keyEvent,
      action === "release" ? 0 : event.repeat ? 2 : 1,
    );
    this.runtime.call("ghostty_key_event_set_key", this.keyEvent, ghosttyKeyForEvent(event));
    const mods =
      (event.shiftKey ? 1 : 0) |
      (event.ctrlKey ? 1 << 1 : 0) |
      (event.altKey ? 1 << 2 : 0) |
      (event.metaKey ? 1 << 3 : 0) |
      (event.getModifierState("CapsLock") ? 1 << 4 : 0) |
      (event.getModifierState("NumLock") ? 1 << 5 : 0);
    this.runtime.call("ghostty_key_event_set_mods", this.keyEvent, mods);
    this.runtime.call(
      "ghostty_key_event_set_consumed_mods",
      this.keyEvent,
      ghosttyConsumedMods(event),
    );
    this.runtime.call("ghostty_key_event_set_composing", this.keyEvent, event.isComposing ? 1 : 0);
    this.runtime.call(
      "ghostty_key_event_set_unshifted_codepoint",
      this.keyEvent,
      ghosttyUnshiftedCodepoint(event, this.keyboardLayoutMap),
    );

    let textPointer = 0;
    let textLength = 0;
    if (event.key.length === 1) {
      textPointer = this.keyTextScratch;
      textLength = encoder.encodeInto(
        event.key,
        this.runtime.memoryBytes().subarray(textPointer, textPointer + KEY_TEXT_SCRATCH_BYTES),
      ).written;
    }
    this.runtime.call("ghostty_key_event_set_utf8", this.keyEvent, textPointer, textLength);

    return this.encodeOutput((output, outputSize) =>
      this.runtime.call(
        "ghostty_key_encoder_encode",
        this.keyEncoder,
        this.keyEvent,
        output,
        outputSize,
        this.writtenSlot,
      ),
    );
  }

  isBracketedPaste(): boolean {
    this.ensureActive();
    return this.modeEnabled(2004);
  }

  encodePaste(data: string, bracketed?: boolean): string {
    this.ensureActive();
    if (data.length === 0) return "";
    let inputPointer = 0;
    let inputLength = 0;
    let usingScratch = false;
    if (!this.writeScratchInUse && data.length * 3 <= WRITE_SCRATCH_BYTES) {
      usingScratch = true;
      this.writeScratchInUse = true;
      inputPointer = this.writeScratch;
      inputLength = encoder.encodeInto(
        data,
        this.runtime.memoryBytes().subarray(inputPointer, inputPointer + WRITE_SCRATCH_BYTES),
      ).written;
    } else {
      const input = encoder.encode(data);
      inputLength = input.length;
      if (inputLength === 0) return "";
      if (!this.writeScratchInUse && inputLength <= WRITE_SCRATCH_BYTES) {
        usingScratch = true;
        this.writeScratchInUse = true;
        inputPointer = this.writeScratch;
      } else {
        inputPointer = this.runtime.allocUninitialized(inputLength);
      }
      this.runtime.memoryBytes().set(input, inputPointer);
    }
    if (inputLength === 0) {
      if (usingScratch) this.writeScratchInUse = false;
      return "";
    }
    const useBrackets = (bracketed ?? this.modeEnabled(2004)) ? 1 : 0;
    try {
      return this.encodeOutput((output, outputSize) =>
        this.runtime.call(
          "ghostty_paste_encode",
          inputPointer,
          inputLength,
          useBrackets,
          output,
          outputSize,
          this.writtenSlot,
        ),
      );
    } finally {
      if (usingScratch) this.writeScratchInUse = false;
      else this.runtime.free(inputPointer, inputLength);
    }
  }

  /** Empty unless the program enabled DEC 1004 focus reporting. */
  encodeFocus(focused: boolean): string {
    this.ensureActive();
    if (!this.modeEnabled(1004)) return "";
    return this.encodeOutput((output, outputSize) =>
      this.runtime.call("ghostty_focus_encode", focused ? 0 : 1, output, outputSize, this.writtenSlot),
    );
  }

  encodeMouse(input: GhosttyMouseInput): string {
    this.ensureActive();
    this.runtime.call(
      "ghostty_mouse_encoder_setopt_from_terminal",
      this.mouseEncoder,
      this.terminal,
    );

    const sizeLayout = this.runtime.layout("GhosttyMouseEncoderSize");
    const size = this.mouseSizeScratch;
    this.runtime.setField(size, "GhosttyMouseEncoderSize", "size", sizeLayout.size);
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "screen_width",
      Math.max(0, Math.round(input.screenWidth)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "screen_height",
      Math.max(0, Math.round(input.screenHeight)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "cell_width",
      Math.max(0, Math.round(input.cellWidth)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "cell_height",
      Math.max(0, Math.round(input.cellHeight)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "padding_top",
      Math.max(0, Math.round(input.paddingTop)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "padding_bottom",
      Math.max(0, Math.round(input.paddingBottom)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "padding_right",
      Math.max(0, Math.round(input.paddingRight)),
    );
    this.runtime.setField(
      size,
      "GhosttyMouseEncoderSize",
      "padding_left",
      Math.max(0, Math.round(input.paddingLeft)),
    );
    this.runtime.call("ghostty_mouse_encoder_setopt", this.mouseEncoder, 2, size);

    const memory = this.runtime.memoryBytes();
    memory[this.scratch] = input.anyButtonPressed ? 1 : 0;
    this.runtime.call("ghostty_mouse_encoder_setopt", this.mouseEncoder, 3, this.scratch);
    this.runtime.memoryBytes()[this.scratch] = 1;
    this.runtime.call("ghostty_mouse_encoder_setopt", this.mouseEncoder, 4, this.scratch);

    this.runtime.call(
      "ghostty_mouse_event_set_action",
      this.mouseEvent,
      input.action === "press" ? 0 : input.action === "release" ? 1 : 2,
    );
    if (input.button === null) {
      this.runtime.call("ghostty_mouse_event_clear_button", this.mouseEvent);
    } else {
      this.runtime.call("ghostty_mouse_event_set_button", this.mouseEvent, input.button);
    }
    this.runtime.call("ghostty_mouse_event_set_mods", this.mouseEvent, input.mods);
    const positionLayout = this.runtime.layout("GhosttyMousePosition");
    const positionView = this.runtime.memoryDataView();
    const xField = positionLayout.fields.x;
    const yField = positionLayout.fields.y;
    if (xField && yField) {
      positionView.setFloat32(this.mousePositionScratch + xField.offset, input.x, true);
      positionView.setFloat32(this.mousePositionScratch + yField.offset, input.y, true);
    }
    this.runtime.call(
      "ghostty_mouse_event_set_position",
      this.mouseEvent,
      this.mousePositionScratch,
    );

    return this.encodeOutput((output, outputSize) =>
      this.runtime.call(
        "ghostty_mouse_encoder_encode",
        this.mouseEncoder,
        this.mouseEvent,
        output,
        outputSize,
        this.writtenSlot,
      ),
    );
  }

  setSelection(anchor: GhosttyPointInput, end: GhosttyPointInput): void {
    this.ensureActive();
    const selectionLayout = this.runtime.layout("GhosttySelection");
    const selection = this.selectionScratch;
    this.runtime.memoryBytes().fill(0, selection, selection + selectionLayout.size);
    this.runtime.setField(selection, "GhosttySelection", "size", selectionLayout.size);
    this.writeGridRef(anchor.x, anchor.y, anchor.tag ?? 1, this.gridRefScratch);
    this.writeGridRef(end.x, end.y, end.tag ?? 1, this.gridRefScratchEnd);
    const startField = selectionLayout.fields.start;
    const endField = selectionLayout.fields.end;
    if (startField && endField) {
      const memory = this.runtime.memoryBytes();
      memory.copyWithin(
        selection + startField.offset,
        this.gridRefScratch,
        this.gridRefScratch + startField.size,
      );
      memory.copyWithin(
        selection + endField.offset,
        this.gridRefScratchEnd,
        this.gridRefScratchEnd + endField.size,
      );
    }
    this.runtime.call("ghostty_terminal_set", this.terminal, 21, selection);
  }

  selectAll(): GhosttySelectionRange["screen"] | null {
    this.ensureActive();
    const layout = this.runtime.layout("GhosttySelection");
    const selection = this.selectionScratch;
    this.runtime.memoryBytes().fill(0, selection, selection + layout.size);
    this.runtime.setField(selection, "GhosttySelection", "size", layout.size);
    if (
      this.runtime.call("ghostty_terminal_select_all", this.terminal, selection) !== GHOSTTY_SUCCESS
    ) {
      return null;
    }
    const startField = layout.fields.start;
    const endField = layout.fields.end;
    if (!startField || !endField) return null;
    const start = this.pointFromGridRef(selection + startField.offset, 2);
    const end = this.pointFromGridRef(selection + endField.offset, 2);
    if (!start || !end) return null;
    this.runtime.call("ghostty_terminal_set", this.terminal, 21, selection);
    return { start, end };
  }

  selectionRange(): GhosttySelectionRange["screen"] | null {
    this.ensureActive();
    const layout = this.runtime.layout("GhosttySelection");
    const selection = this.selectionScratch;
    this.runtime.memoryBytes().fill(0, selection, selection + layout.size);
    this.runtime.setField(selection, "GhosttySelection", "size", layout.size);
    if (
      this.runtime.call("ghostty_terminal_get", this.terminal, 31, selection) !== GHOSTTY_SUCCESS
    ) {
      return null;
    }
    const startField = layout.fields.start;
    const endField = layout.fields.end;
    if (!startField || !endField) return null;
    const start = this.pointFromGridRef(selection + startField.offset, 2);
    const end = this.pointFromGridRef(selection + endField.offset, 2);
    return start && end ? { start, end } : null;
  }

  /** Checks whether a non-empty selection exists without allocating or decoding its UTF-8 text. */
  hasSelection(): boolean {
    this.ensureActive();
    this.runtime.memoryDataView().setUint32(this.writtenSlot, 0, true);
    const sizeResult = this.runtime.call(
      "ghostty_terminal_selection_format_buf",
      this.terminal,
      this.selectionFormatOptions,
      0,
      0,
      this.writtenSlot,
    );
    return (
      sizeResult === GHOSTTY_OUT_OF_SPACE &&
      this.runtime.memoryDataView().getUint32(this.writtenSlot, true) > 0
    );
  }

  selectWord(col: number, row: number): GhosttySelectionRange | null {
    return this.selectAt(
      "GhosttyTerminalSelectWordOptions",
      "ghostty_terminal_select_word",
      col,
      row,
    );
  }

  selectLine(col: number, row: number): GhosttySelectionRange | null {
    return this.selectAt(
      "GhosttyTerminalSelectLineOptions",
      "ghostty_terminal_select_line",
      col,
      row,
    );
  }

  hyperlinkAt(col: number, row: number): string | null {
    this.ensureActive();
    this.writeGridRef(col, row, 1, this.gridRefScratch);
    const encoded = this.encodeOutput((output, outputSize) =>
      this.runtime.call(
        "ghostty_grid_ref_hyperlink_uri",
        this.gridRefScratch,
        output,
        outputSize,
        this.writtenSlot,
      ),
    );
    return encoded.length > 0 ? encoded : null;
  }

  clearSelection(): void {
    this.ensureActive();
    this.runtime.call("ghostty_terminal_set", this.terminal, 21, 0);
  }

  snapshot(): GhosttySnapshot {
    this.ensureActive();
    this.assertSuccess(
      "ghostty_render_state_update",
      this.runtime.call("ghostty_render_state_update", this.renderState, this.terminal),
    );
    const cols = this.getU16(RENDER_DATA.cols);
    const rowCount = this.getU16(RENDER_DATA.rows);
    const dirty = this.getU32(RENDER_DATA.dirty);
    const foreground = this.getColor(RENDER_DATA.foreground, { r: 229, g: 231, b: 235 });
    const background = this.getColor(RENDER_DATA.background, { r: 0, g: 0, b: 0 });
    const cursorHasValue = this.getBool(RENDER_DATA.cursorHasValue);
    const cursor = cursorHasValue ? this.getColor(RENDER_DATA.cursor, foreground) : foreground;
    const cursorInViewport = this.getBool(RENDER_DATA.cursorInViewport);
    const cursorVisible = this.getBool(RENDER_DATA.cursorVisible) && cursorInViewport;
    const cursorX = cursorInViewport ? this.getU16(RENDER_DATA.cursorX) : -1;
    const cursorY = cursorInViewport ? this.getU16(RENDER_DATA.cursorY) : -1;

    const gridResized =
      this.rows.length !== rowCount || this.rows.some((row) => row.cells.length !== cols);
    if (gridResized) {
      if (dirty === 2) {
        // Full refresh populates every row from the iterator below; skip allocating a throwaway empty grid.
        this.rows = new Array<GhosttyRow>(rowCount);
      } else {
        this.rows = Array.from({ length: rowCount }, () => this.emptyRow(cols, foreground, background));
      }
    }

    let dirtyRows: ReadonlySet<number> = EMPTY_DIRTY_ROWS;
    if (dirty !== 0) {
      const mutableDirtyRows = new Set<number>();
      dirtyRows = mutableDirtyRows;
      this.assertSuccess(
        "ghostty_render_state_get(row iterator)",
        this.runtime.call(
          "ghostty_render_state_get",
          this.renderState,
          RENDER_DATA.rowIterator,
          this.rowIteratorSlot,
        ),
      );
      const iterator = this.runtime.readPointer(this.rowIteratorSlot);
      let rowIndex = 0;
      while (
        rowIndex < rowCount &&
        this.runtime.call("ghostty_render_state_row_iterator_next", iterator) !== 0
      ) {
        const rowDirty = dirty === 2 || this.getRowBool(iterator, ROW_DATA.dirty);
        if (rowDirty) {
          this.rows[rowIndex] = this.readRow(iterator, cols, foreground, background);
          mutableDirtyRows.add(rowIndex);
          this.runtime.memoryBytes()[this.scratch] = 0;
          this.runtime.call("ghostty_render_state_row_set", iterator, 0, this.scratch);
        }
        rowIndex += 1;
      }
      if (gridResized && dirty === 2) {
        for (; rowIndex < rowCount; rowIndex += 1) {
          this.rows[rowIndex] = this.emptyRow(cols, foreground, background);
        }
      }
      this.runtime.memoryDataView().setUint32(this.scratch, 0, true);
      this.runtime.call("ghostty_render_state_set", this.renderState, 0, this.scratch);
    }

    return {
      cols,
      rows: rowCount,
      foreground,
      background,
      cursor,
      cursorX,
      cursorY,
      cursorVisible,
      cursorBlinking: this.getBool(RENDER_DATA.cursorBlinking),
      cursorStyle: this.getU32(RENDER_DATA.cursorStyle),
      dirtyRows,
      rowData: this.rows,
    };
  }

  /** How many cells the terminal gives one character: 0, 1 or 2. */
  graphemeWidth(grapheme: string): number {
    this.ensureActive();
    let width = 0;
    let joined = false;
    for (const character of grapheme) {
      const code = character.codePointAt(0) ?? 0;
      if (code === 0xfe0f) joined = true;
      width = Math.max(width, this.runtime.call("ghostty_unicode_codepoint_width", code));
    }
    return joined && width === 1 ? 2 : width;
  }

  /** The images the program placed (Kitty graphics). */
  images(): KittyImages {
    this.ensureActive();
    if (!this.kittyImages) throw new Error("libghostty-vt terminal is not initialized");
    return this.kittyImages;
  }

  selectionText(): string {
    this.ensureActive();
    return this.encodeOutput((output, outputSize) =>
      this.runtime.call(
        "ghostty_terminal_selection_format_buf",
        this.terminal,
        this.selectionFormatOptions,
        output,
        outputSize,
        this.writtenSlot,
      ),
    );
  }

  viewportPointToScreen(col: number, row: number): { x: number; y: number } | null {
    return this.convertPoint(col, row, 1, 2);
  }

  screenPointToViewport(col: number, row: number): { x: number; y: number } | null {
    return this.convertPoint(col, row, 2, 1);
  }

  private convertPoint(
    col: number,
    row: number,
    fromTag: 1 | 2,
    toTag: 1 | 2,
  ): { x: number; y: number } | null {
    this.ensureActive();
    this.writeGridRef(col, row, fromTag, this.gridRefScratch);
    return this.pointFromGridRef(this.gridRefScratch, toTag);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.mouseEvent) this.runtime.call("ghostty_mouse_event_free", this.mouseEvent);
    if (this.mouseEncoder) this.runtime.call("ghostty_mouse_encoder_free", this.mouseEncoder);
    if (this.keyEvent) this.runtime.call("ghostty_key_event_free", this.keyEvent);
    if (this.keyEncoder) this.runtime.call("ghostty_key_encoder_free", this.keyEncoder);
    if (this.rowCellsSlot) {
      const cells = this.runtime.readPointer(this.rowCellsSlot);
      if (cells) this.runtime.call("ghostty_render_state_row_cells_free", cells);
    }
    if (this.rowIteratorSlot) {
      const iterator = this.runtime.readPointer(this.rowIteratorSlot);
      if (iterator) this.runtime.call("ghostty_render_state_row_iterator_free", iterator);
    }
    this.kittyImages?.dispose();
    if (this.renderState) this.runtime.call("ghostty_render_state_free", this.renderState);
    if (this.terminal) {
      if (this.ptyWriterId) this.runtime.detachPtyWriter(this.terminal, this.ptyWriterId);
      this.runtime.call("ghostty_terminal_free", this.terminal);
    }
    if (this.style) this.runtime.free(this.style, this.runtime.layout("GhosttyStyle").size);
    if (this.cellQuery) this.runtime.free(this.cellQuery, CELL_QUERY.size);
    if (this.scrollbar) {
      this.runtime.free(this.scrollbar, this.runtime.layout("GhosttyTerminalScrollbar").size);
    }
    if (this.selectionFormatOptions) {
      this.runtime.free(this.selectionFormatOptions, SELECTION_FORMAT_OPTIONS_SIZE);
    }
    if (this.selectionScratch) {
      this.runtime.free(this.selectionScratch, this.runtime.layout("GhosttySelection").size);
    }
    if (this.coordinateScratch) {
      this.runtime.free(this.coordinateScratch, this.runtime.layout("GhosttyPointCoordinate").size);
    }
    const gridRefSize = this.runtime.layout("GhosttyGridRef").size;
    if (this.gridRefScratchEnd) this.runtime.free(this.gridRefScratchEnd, gridRefSize);
    if (this.gridRefScratch) this.runtime.free(this.gridRefScratch, gridRefSize);
    if (this.pointScratch) {
      this.runtime.free(this.pointScratch, this.runtime.layout("GhosttyPoint").size);
    }
    if (this.scrollScratch) {
      this.runtime.free(
        this.scrollScratch,
        this.runtime.layout("GhosttyTerminalScrollViewport").size,
      );
    }
    if (this.mousePositionScratch) {
      this.runtime.free(this.mousePositionScratch, this.runtime.layout("GhosttyMousePosition").size);
    }
    if (this.mouseSizeScratch) {
      this.runtime.free(this.mouseSizeScratch, this.runtime.layout("GhosttyMouseEncoderSize").size);
    }
    if (this.keyTextScratch) this.runtime.free(this.keyTextScratch, KEY_TEXT_SCRATCH_BYTES);
    if (this.encodeScratch) this.runtime.free(this.encodeScratch, ENCODE_SCRATCH_BYTES);
    if (this.writeScratch) this.runtime.free(this.writeScratch, WRITE_SCRATCH_BYTES);
    if (this.writtenSlot) this.runtime.call("ghostty_wasm_free_usize", this.writtenSlot);
    if (this.scratch) this.runtime.free(this.scratch, 16);
    if (this.graphemes) this.runtime.free(this.graphemes, this.graphemeCapacity);
    for (const slot of [
      this.mouseEventSlot,
      this.mouseEncoderSlot,
      this.keyEventSlot,
      this.keyEncoderSlot,
      this.rowCellsSlot,
      this.rowIteratorSlot,
      this.renderStateSlot,
      this.terminalSlot,
    ]) {
      this.runtime.freeOpaque(slot);
    }
  }

  /** Reads a DEC private mode; an unknown mode reads as off. */
  private modeEnabled(mode: number): boolean {
    this.runtime.memoryBytes()[this.scratch] = 0;
    return (
      this.runtime.call("ghostty_terminal_mode_get", this.terminal, mode, this.scratch) ===
        GHOSTTY_SUCCESS && this.runtime.memoryBytes()[this.scratch] !== 0
    );
  }

  private encodeOutput(encode: (output: number, outputSize: number) => number): string {
    this.runtime.memoryDataView().setUint32(this.writtenSlot, 0, true);
    const firstResult = encode(this.encodeScratch, ENCODE_SCRATCH_BYTES);
    const firstSize = this.runtime.memoryDataView().getUint32(this.writtenSlot, true);
    if (firstResult === GHOSTTY_SUCCESS) {
      return firstSize === 0
        ? ""
        : decoder.decode(
            this.runtime.memoryBytes().subarray(this.encodeScratch, this.encodeScratch + firstSize),
          );
    }
    if (firstResult !== GHOSTTY_OUT_OF_SPACE || firstSize === 0) return "";

    const output = this.runtime.allocUninitialized(firstSize);
    try {
      const result = encode(output, firstSize);
      const outputLength = this.runtime.memoryDataView().getUint32(this.writtenSlot, true);
      return result === GHOSTTY_SUCCESS && outputLength > 0
        ? decoder.decode(this.runtime.memoryBytes().subarray(output, output + outputLength))
        : "";
    } finally {
      this.runtime.free(output, firstSize);
    }
  }

  private readRow(
    iterator: number,
    cols: number,
    defaultForeground: GhosttyColor,
    defaultBackground: GhosttyColor,
  ): GhosttyRow {
    this.assertSuccess(
      "ghostty_render_state_row_get(raw)",
      this.runtime.call("ghostty_render_state_row_get", iterator, ROW_DATA.raw, this.scratch),
    );
    const rawRow = this.runtime.memoryDataView().getBigUint64(this.scratch, true);
    this.runtime.memoryBytes()[this.scratch + 8] = 0;
    this.assertSuccess(
      "ghostty_row_get(wrap continuation)",
      this.runtime.call("ghostty_row_get", rawRow, 2, this.scratch + 8),
    );
    const isWrapContinuation = this.runtime.memoryBytes()[this.scratch + 8] !== 0;
    this.runtime.memoryBytes()[this.scratch + 8] = 0;
    this.assertSuccess(
      "ghostty_row_get(wrap)",
      this.runtime.call("ghostty_row_get", rawRow, 1, this.scratch + 8),
    );
    const wrapsToNext = this.runtime.memoryBytes()[this.scratch + 8] !== 0;

    this.assertSuccess(
      "ghostty_render_state_row_get(cells)",
      this.runtime.call(
        "ghostty_render_state_row_get",
        iterator,
        ROW_DATA.cells,
        this.rowCellsSlot,
      ),
    );
    const cellsIterator = this.runtime.readPointer(this.rowCellsSlot);
    const styleSize = this.styleSize;
    const cellsNext = this.runtime.fn("ghostty_render_state_row_cells_next");
    const cellsGetMulti = this.runtime.fn("ghostty_render_state_row_cells_get_multi");
    const inverseAt = this.styleInverseAt;
    const faintAt = this.styleFaintAt;
    const boldAt = this.styleBoldAt;
    const italicAt = this.styleItalicAt;
    const invisibleAt = this.styleInvisibleAt;
    const strikeAt = this.styleStrikeAt;
    const overlineAt = this.styleOverlineAt;
    const underlineAt = this.styleUnderlineAt;
    const plainForeground = rgbOf(defaultForeground);
    const plainBackground = rgbOf(defaultBackground);
    const cells: GhosttyCell[] = [];
    this.rowTextParts.length = 0;
    while (cells.length < cols && cellsNext(cellsIterator) !== 0) {
      this.runtime.memoryBytes().fill(0, this.style, this.style + styleSize);
      this.runtime.setField(this.style, "GhosttyStyle", "size", styleSize);
      const result = cellsGetMulti(
        cellsIterator,
        5,
        this.cellQuery + CELL_QUERY.keys,
        this.cellQuery + CELL_QUERY.values,
        this.cellQuery + CELL_QUERY.written,
      );
      const queryView = this.runtime.memoryDataView();
      const written = queryView.getUint32(this.cellQuery + CELL_QUERY.written, true);
      if (written < 3) this.assertSuccess("ghostty_render_state_row_cells_get_multi", result);
      const graphemeLength = queryView.getUint32(this.cellQuery + CELL_QUERY.graphemesLength, true);
      const selected = queryView.getUint8(this.cellQuery + CELL_QUERY.selected) !== 0;
      let background =
        written >= 4 ? readRgb(queryView, this.cellQuery + CELL_QUERY.background) : plainBackground;
      let foreground =
        written === 5
          ? readRgb(queryView, this.cellQuery + CELL_QUERY.foreground)
          : written === 3
            ? this.getCellColor(cellsIterator, CELL_DATA.foreground, plainForeground)
            : plainForeground;
      let code = 0;
      let text = "";
      if (graphemeLength > 0) {
        const bufferSize = graphemeLength * 4;
        if (bufferSize > this.graphemeCapacity) {
          const capacity = Math.max(bufferSize, this.graphemeCapacity * 2);
          const buffer = this.runtime.allocUninitialized(capacity);
          this.runtime.free(this.graphemes, this.graphemeCapacity);
          this.graphemes = buffer;
          this.graphemeCapacity = capacity;
        }
        if (
          this.runtime.call(
            "ghostty_render_state_row_cells_get",
            cellsIterator,
            CELL_DATA.graphemes,
            this.graphemes,
          ) === GHOSTTY_SUCCESS
        ) {
          // Byte allocations need not be 4-byte aligned; use DataView instead of Uint32Array.
          const view = this.runtime.memoryDataView();
          code = graphemeLength === 1 ? view.getUint32(this.graphemes, true) : -1;
          if (!isPlainCode(code)) text = ghosttyCellText(view, graphemeLength, this.graphemes);
        }
      }
      let wide = 0;
      // A wrap spacer in the final column can follow a spacer tail.
      if (code === 0 && (cells.at(-1)?.text.length || cells.length === cols - 1)) {
        this.assertSuccess(
          "ghostty_render_state_row_cells_get(raw)",
          this.runtime.call(
            "ghostty_render_state_row_cells_get",
            cellsIterator,
            CELL_DATA.raw,
            this.scratch,
          ),
        );
        const rawCell = this.runtime.memoryDataView().getBigUint64(this.scratch, true);
        this.runtime.memoryDataView().setUint32(this.scratch + 8, 0, true);
        this.assertSuccess(
          "ghostty_cell_get(wide)",
          this.runtime.call("ghostty_cell_get", rawCell, RAW_CELL_DATA.wide, this.scratch + 8),
        );
        wide = this.runtime.memoryDataView().getUint32(this.scratch + 8, true);
      }
      // Read the style after allocation and ABI calls, which can grow WASM memory.
      const styleView = this.runtime.memoryDataView();
      if (styleView.getUint8(inverseAt) !== 0) [foreground, background] = [background, foreground];
      const faint = styleView.getUint8(faintAt) !== 0;
      const bold = styleView.getUint8(boldAt) !== 0;
      const italic = styleView.getUint8(italicAt) !== 0;
      const invisible = styleView.getUint8(invisibleAt) !== 0;
      const strikethrough = styleView.getUint8(strikeAt) !== 0;
      const overline = styleView.getUint8(overlineAt) !== 0;
      const underline = styleView.getInt32(underlineAt, true) !== 0;
      const plain = isPlainCode(code) ? this.plainCells.cell(code, foreground, background) : null;
      const styled =
        selected || wide !== 0 || faint || bold || italic || invisible || strikethrough || overline || underline;
      if (plain && !styled) {
        cells.push(plain);
      } else {
        const backgroundColor = colorOf(background);
        const foregroundColor = colorOf(foreground);
        cells.push({
          text: plain?.text ?? text,
          wide,
          foreground: faint ? blend(foregroundColor, backgroundColor) : foregroundColor,
          background: backgroundColor,
          bold,
          italic,
          invisible,
          strikethrough,
          overline,
          underline,
          selected,
        });
      }
      this.rowTextParts.push((plain?.text ?? text) || " ");
    }
    while (cells.length < cols) {
      cells.push(this.emptyCell(defaultForeground, defaultBackground));
      this.rowTextParts.push(" ");
    }
    const rowText = this.rowTextParts.join("").trimEnd();
    this.rowTextParts.length = 0;
    return {
      cells,
      text: rowText,
      isWrapContinuation,
      wrapsToNext,
    };
  }

  private writeGridRef(col: number, row: number, tag: 1 | 2, target: number): void {
    const pointLayout = this.runtime.layout("GhosttyPoint");
    this.runtime.memoryBytes().fill(0, this.pointScratch, this.pointScratch + pointLayout.size);
    this.runtime.setField(this.pointScratch, "GhosttyPoint", "tag", tag);
    const pointValue = pointLayout.fields.value;
    if (pointValue) {
      const view = this.runtime.memoryDataView();
      view.setUint16(this.pointScratch + pointValue.offset, Math.max(0, col), true);
      view.setUint32(this.pointScratch + pointValue.offset + 4, Math.max(0, row), true);
    }
    const gridRefSize = this.runtime.layout("GhosttyGridRef").size;
    this.runtime.memoryBytes().fill(0, target, target + gridRefSize);
    this.runtime.setField(target, "GhosttyGridRef", "size", gridRefSize);
    const result = this.runtime.call(
      "ghostty_terminal_grid_ref",
      this.terminal,
      this.pointScratch,
      target,
    );
    this.assertSuccess("ghostty_terminal_grid_ref", result);
  }

  private selectAt(
    optionsName: "GhosttyTerminalSelectWordOptions" | "GhosttyTerminalSelectLineOptions",
    operation: "ghostty_terminal_select_word" | "ghostty_terminal_select_line",
    col: number,
    row: number,
  ): GhosttySelectionRange | null {
    this.ensureActive();
    const optionsLayout = this.runtime.layout(optionsName);
    const selectionLayout = this.runtime.layout("GhosttySelection");
    const options = this.runtime.alloc(optionsLayout.size);
    let range: GhosttySelectionRange | null = null;
    try {
      this.runtime.setField(options, optionsName, "size", optionsLayout.size);
      this.writeGridRef(col, row, 1, this.gridRefScratch);
      const refField = optionsLayout.fields.ref;
      if (refField) {
        this.runtime
          .memoryBytes()
          .copyWithin(
            options + refField.offset,
            this.gridRefScratch,
            this.gridRefScratch + refField.size,
          );
      }
      const selection = this.selectionScratch;
      this.runtime.memoryBytes().fill(0, selection, selection + selectionLayout.size);
      this.runtime.setField(selection, "GhosttySelection", "size", selectionLayout.size);
      const result = this.runtime.call(operation, this.terminal, options, selection);
      if (result === GHOSTTY_SUCCESS) {
        const startField = selectionLayout.fields.start;
        const endField = selectionLayout.fields.end;
        if (startField && endField) {
          const start = selection + startField.offset;
          const end = selection + endField.offset;
          const viewportStart = this.pointFromGridRef(start, 1);
          const viewportEnd = this.pointFromGridRef(end, 1);
          const screenStart = this.pointFromGridRef(start, 2);
          const screenEnd = this.pointFromGridRef(end, 2);
          if (viewportStart && viewportEnd && screenStart && screenEnd) {
            range = {
              viewport: { start: viewportStart, end: viewportEnd },
              screen: { start: screenStart, end: screenEnd },
            };
          }
        }
        this.runtime.call("ghostty_terminal_set", this.terminal, 21, selection);
      }
    } finally {
      this.runtime.free(options, optionsLayout.size);
    }
    return range;
  }

  private pointFromGridRef(ref: number, tag: 1 | 2): { x: number; y: number } | null {
    const coordinateLayout = this.runtime.layout("GhosttyPointCoordinate");
    this.runtime
      .memoryBytes()
      .fill(0, this.coordinateScratch, this.coordinateScratch + coordinateLayout.size);
    const result = this.runtime.call(
      "ghostty_terminal_point_from_grid_ref",
      this.terminal,
      ref,
      tag,
      this.coordinateScratch,
    );
    return result === GHOSTTY_SUCCESS
      ? {
          x: this.runtime.readField(this.coordinateScratch, "GhosttyPointCoordinate", "x"),
          y: this.runtime.readField(this.coordinateScratch, "GhosttyPointCoordinate", "y"),
        }
      : null;
  }

  private getU16(data: number): number {
    this.runtime.memoryDataView().setUint16(this.scratch, 0, true);
    this.assertSuccess(
      "ghostty_render_state_get",
      this.runtime.call("ghostty_render_state_get", this.renderState, data, this.scratch),
    );
    return this.runtime.memoryDataView().getUint16(this.scratch, true);
  }

  private getU32(data: number): number {
    this.runtime.memoryDataView().setUint32(this.scratch, 0, true);
    this.assertSuccess(
      "ghostty_render_state_get",
      this.runtime.call("ghostty_render_state_get", this.renderState, data, this.scratch),
    );
    return this.runtime.memoryDataView().getUint32(this.scratch, true);
  }

  private getBool(data: number): boolean {
    this.runtime.memoryBytes()[this.scratch] = 0;
    this.assertSuccess(
      "ghostty_render_state_get",
      this.runtime.call("ghostty_render_state_get", this.renderState, data, this.scratch),
    );
    return this.runtime.memoryBytes()[this.scratch] !== 0;
  }

  private getColor(data: number, fallback: GhosttyColor): GhosttyColor {
    this.runtime.memoryBytes().fill(0, this.scratch, this.scratch + 3);
    const result = this.runtime.call(
      "ghostty_render_state_get",
      this.renderState,
      data,
      this.scratch,
    );
    return result === GHOSTTY_SUCCESS ? this.readColor(this.scratch) : fallback;
  }

  private getRowBool(iterator: number, data: number): boolean {
    this.runtime.memoryBytes()[this.scratch] = 0;
    return (
      this.runtime.call("ghostty_render_state_row_get", iterator, data, this.scratch) ===
        GHOSTTY_SUCCESS && this.runtime.memoryBytes()[this.scratch] !== 0
    );
  }

  private getCellColor(iterator: number, data: number, fallback: number): number {
    this.runtime.memoryBytes().fill(0, this.scratch, this.scratch + 3);
    const result = this.runtime.call(
      "ghostty_render_state_row_cells_get",
      iterator,
      data,
      this.scratch,
    );
    return result === GHOSTTY_SUCCESS ? readRgb(this.runtime.memoryDataView(), this.scratch) : fallback;
  }

  private readColor(pointer: number): GhosttyColor {
    const view = this.runtime.memoryDataView();
    return {
      r: view.getUint8(pointer),
      g: view.getUint8(pointer + 1),
      b: view.getUint8(pointer + 2),
    };
  }

  private emptyRow(
    cols: number,
    foreground: GhosttyColor,
    background: GhosttyColor,
  ): GhosttyRow {
    return {
      cells: Array.from({ length: cols }, () => this.emptyCell(foreground, background)),
      text: "",
      isWrapContinuation: false,
      wrapsToNext: false,
    };
  }

  private emptyCell(foreground: GhosttyColor, background: GhosttyColor): GhosttyCell {
    return this.plainCells.cell(0, rgbOf(foreground), rgbOf(background));
  }

  private assertSuccess(operation: string, result: number): void {
    if (result !== GHOSTTY_SUCCESS) throw new Error(`${operation} failed with result ${result}`);
  }

  private ensureActive(): void {
    if (this.disposed) throw new Error("libghostty-vt terminal has been disposed");
  }
}

export function ghosttyColorsEqual(left: GhosttyColor, right: GhosttyColor): boolean {
  return sameColor(left, right);
}
