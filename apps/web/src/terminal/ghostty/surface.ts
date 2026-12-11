import { terminalGridCellAt } from "./terminalGridCellAt";
import { isTerminalCopyShortcut, isTerminalPasteShortcut } from "./surfaceShortcuts";
export { isTerminalCopyShortcut } from "./surfaceShortcuts";
import { resolveEventKeys } from "@goat2/shared/keybindings";
import { shouldBlinkTerminalCursor, terminalContentOriginY } from "./surfaceGeometry";
export { terminalContentOriginY } from "./surfaceGeometry";
import {
  isSameTerminalLink,
  terminalLinkAtPositionWithRange,
  type TerminalLinkWithRange,
} from "./surfaceLinks";
import {
  ensureTerminalSymbolsFont,
  terminalFontFamily,
  loadTerminalFontFamily,
  terminalFontSize,
} from "./surfaceFont";
import { isMacPlatform } from "../../lib/utils";
import { SELECTION_MULTI_CLICK_INTERVAL_MS } from "../../lib/selectionActions";
import {
  GhosttyTerminalCore,
  type GhosttyScrollbar,
  type GhosttySnapshot,
  type GhosttyTheme,
} from "./core";
import {
  measureGhosttyCell,
  renderGhosttySnapshot,
  terminalGridSize,
  type GhosttyCellMetrics,
} from "./renderer";
import { observeResize } from "../../lib/observeResize";
import { t } from "gt-react";
import { DEFAULT_LOCALE } from "../../i18n/locales";
import { getI18nSnapshot, subscribeI18n } from "../../i18n/runtime";
import { withTerminalInputOrder } from "../../state/terminalInputOrder";
import { TerminalPredictiveEcho } from "@goat2/client";

const CONTENT_PADDING = 4;
const MIN_SCROLLBAR_THUMB_HEIGHT = 18;
const CURSOR_BLINK_INTERVAL_MS = 500;
const TERMINAL_LINK_HOVER_DELAY_MS = 250;
const PASTE_CHUNK_BYTES = 128 * 1024;
const pasteChunkEncoder = new TextEncoder();
let pasteChunkBuffer: Uint8Array | null = null;
const PASTE_START_LENGTH = "\x1b[200~".length;
const PASTE_END_LENGTH = "\x1b[201~".length;
/** v1 wrote input synchronously, so a failure surfaced as an uncaught error from the event. */
function reportInputFailure(sent: Promise<void> | void): void {
  void sent?.catch((error: unknown) => reportError(error));
}
/** End an unterminated synchronized update instead of freezing the last frame. */
const SYNCHRONIZED_OUTPUT_RENDER_TIMEOUT_MS = 500;
export interface GhosttyTerminalFont {
  readonly family?: string;
  readonly size?: number;
}

export interface TerminalScrollbarGeometry {
  readonly thumbHeight: number;
  readonly thumbTop: number;
  readonly maxOffset: number;
}

function terminalScrollbarGeometry(
  state: GhosttyScrollbar,
  trackHeight: number,
): TerminalScrollbarGeometry | null {
  const total = Math.max(0, state.total);
  const len = Math.max(0, Math.min(state.len, total));
  const maxOffset = Math.max(0, total - len);
  if (trackHeight <= 0 || len <= 0 || maxOffset === 0) return null;
  const thumbHeight = Math.min(
    trackHeight,
    Math.max(MIN_SCROLLBAR_THUMB_HEIGHT, (trackHeight * len) / total),
  );
  const travel = Math.max(0, trackHeight - thumbHeight);
  const offset = Math.max(0, Math.min(state.offset, maxOffset));
  return {
    thumbHeight,
    thumbTop: travel * (offset / maxOffset),
    maxOffset,
  };
}

function terminalScrollbarOffsetAtPointer(
  state: GhosttyScrollbar,
  trackHeight: number,
  pointerY: number,
  pointerOffset: number,
): number {
  const geometry = terminalScrollbarGeometry(state, trackHeight);
  if (geometry === null) return 0;
  const travel = Math.max(0, trackHeight - geometry.thumbHeight);
  if (travel === 0) return 0;
  const thumbTop = Math.max(0, Math.min(pointerY - pointerOffset, travel));
  return Math.round((thumbTop / travel) * geometry.maxOffset);
}

/** Primes native and Electron menu copy from the focused textarea; canvas has no DOM selection. */
export function primeTerminalCopyInput(
  input: Pick<HTMLTextAreaElement, "value" | "select">,
  selection: string,
): void {
  input.value = selection;
  if (selection.length === 0) return;
  input.select();
}

export function clearPrimedTerminalCopyInput(
  input: Pick<HTMLTextAreaElement, "value">,
  primedSelection: string,
): void {
  // Only clear the parked copy; other text may be an active CJK composition.
  if (primedSelection.length === 0 || input.value !== primedSelection) return;
  input.value = "";
}

export function applyTerminalCopyEvent(
  selection: string,
  clipboardData: { setData: (type: string, data: string) => void } | null | undefined,
): { preventDefault: boolean; claimWriteFallback: boolean } {
  if (selection.length === 0 || !clipboardData) {
    return { preventDefault: false, claimWriteFallback: false };
  }
  clipboardData.setData("text/plain", selection);
  return { preventDefault: true, claimWriteFallback: true };
}

// X11/Wayland expects middle-click paste; macOS and Windows use it for autoscroll.
function isMiddleClickPastePlatform(): boolean {
  return /linux|bsd/i.test(navigator.platform);
}

/** The predicted-echo layer over the cursor cell (Perf-R6c), styled like the IME preedit but without its underline. */
function createPredictionOverlay(mount: HTMLElement): HTMLDivElement {
  const prediction = document.createElement("div");
  prediction.className = "goat-ghostty-prediction";
  prediction.setAttribute("aria-hidden", "true");
  prediction.hidden = true;
  prediction.style.cssText = "position:absolute;z-index:1;pointer-events:none;white-space:pre;";
  mount.append(prediction);
  return prediction;
}

function isTerminalCompositionCommitInput(event: Pick<InputEvent, "inputType">): boolean {
  return (
    event.inputType === "" ||
    event.inputType === "insertCompositionText" ||
    event.inputType === "insertFromComposition"
  );
}

export function isTerminalCompositionKey(
  event: Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">,
  composing: boolean,
): boolean {
  return event.isComposing || composing || event.key === "Process" || event.keyCode === 229;
}

function isTerminalAltGraphText(event: Pick<KeyboardEvent, "getModifierState" | "key">): boolean {
  return event.getModifierState("AltGraph") && [...event.key].length === 1;
}

function shouldReportTerminalMouse(
  tracking: boolean,
  event: Pick<MouseEvent, "ctrlKey" | "metaKey" | "shiftKey">,
): boolean {
  return tracking && !event.shiftKey && !event.ctrlKey && !event.metaKey;
}

// macOS Chromium reports Control-click as a primary press and opens the context menu on it.
function isTerminalPrimaryPress(event: Pick<MouseEvent, "button" | "ctrlKey">): boolean {
  return event.button === 0 && !(event.ctrlKey && isMacPlatform(navigator.platform));
}

type TerminalMouseAction = "press" | "release" | "motion";

export function resolveTerminalMouseData(
  action: TerminalMouseAction,
  data: string,
  previousMotionData: string,
): { readonly send: boolean; readonly nextMotionData: string } {
  const nextMotionData = action === "motion" ? data : "";
  return {
    send: data.length > 0 && (action !== "motion" || data !== previousMotionData),
    nextMotionData,
  };
}

function resolveTerminalMouseTrackingState(
  previousTracking: boolean,
  tracking: boolean,
  motionData: string,
): { readonly tracking: boolean; readonly motionData: string } {
  return {
    tracking,
    motionData: previousTracking === tracking ? motionData : "",
  };
}

export function terminalWheelDeltaRows(
  event: Pick<WheelEvent, "deltaY" | "deltaMode">,
  cellHeight: number,
  viewportRows: number,
  remainder: number,
): { readonly rows: number; readonly remainder: number } {
  const pixels =
    event.deltaMode === 1
      ? event.deltaY * cellHeight
      : event.deltaMode === 2
        ? event.deltaY * viewportRows * cellHeight
        : event.deltaY;
  const total = remainder + pixels / cellHeight;
  const rows = Math.trunc(total);
  return { rows, remainder: total - rows };
}

// Ramp from 1 to 15 rows per autoscroll tick over the first 50px past the edge, as xterm.js does.
const SELECTION_AUTOSCROLL_RAMP_PX = 50;
const SELECTION_AUTOSCROLL_MAX_ROWS = 15;

export function terminalSelectionAutoscrollRows(
  clientY: number,
  top: number,
  bottom: number,
): number {
  const distance = clientY < top ? clientY - top : clientY > bottom ? clientY - bottom : 0;
  if (distance === 0) return 0;
  const ramp = Math.max(-1, Math.min(1, distance / SELECTION_AUTOSCROLL_RAMP_PX));
  return Math.sign(ramp) + Math.round(ramp * (SELECTION_AUTOSCROLL_MAX_ROWS - 1));
}

function terminalWheelArrowData(rows: number, applicationCursorKeys: boolean): string {
  if (rows === 0) return "";
  const sequence =
    rows < 0
      ? applicationCursorKeys
        ? "\u001bOA"
        : "\u001b[A"
      : applicationCursorKeys
        ? "\u001bOB"
        : "\u001b[B";
  return sequence.repeat(Math.abs(rows));
}

function ghosttyMouseButton(button: number): number | null {
  switch (button) {
    case 0:
      return 1;
    case 1:
      return 3;
    case 2:
      return 2;
    case 3:
      return 4;
    case 4:
      return 5;
    default:
      return null;
  }
}

export interface TerminalSelectionClickSequence {
  readonly count: number;
  readonly time: number;
  readonly x: number;
  readonly y: number;
}

const TERMINAL_LINK_DRAG_THRESHOLD_PX = 4;

export function advanceTerminalSelectionClickSequence(
  previous: TerminalSelectionClickSequence | null,
  event: Pick<PointerEvent, "clientX" | "clientY" | "timeStamp">,
): TerminalSelectionClickSequence {
  const repeats =
    previous !== null &&
    event.timeStamp - previous.time <= SELECTION_MULTI_CLICK_INTERVAL_MS &&
    Math.hypot(event.clientX - previous.x, event.clientY - previous.y) <=
      TERMINAL_LINK_DRAG_THRESHOLD_PX;
  return {
    count: repeats ? (previous.count >= 3 ? 1 : previous.count + 1) : 1,
    time: event.timeStamp,
    x: event.clientX,
    y: event.clientY,
  };
}

export interface GhosttySelectionPosition {
  readonly start: { readonly x: number; readonly y: number };
  readonly end: { readonly x: number; readonly y: number };
}

export interface GhosttyTerminalSurfaceOptions {
  readonly theme: GhosttyTheme;
  readonly font?: GhosttyTerminalFont;
  readonly transparentBackground?: boolean;
  /** Read after font and WASM loading. */
  readonly visible?: boolean;
  readonly onData: (data: string) => void;
  readonly onResize: (cols: number, rows: number) => void;
  readonly onSelectionChange: () => void;
  readonly beforeKey: (event: KeyboardEvent) => boolean;
  readonly onLinkActivate: (text: string, event: MouseEvent) => void;
  readonly canActivateLink?: (text: string) => boolean;
  readonly validateLink?: (text: string) => Promise<boolean>;
  /**
   * Reports hovered candidates once their rendered text is stable for 250 ms; null cancels.
   * `fallbackText` is the candidate's shorter reading, used when `text` is no file.
   */
  readonly onLinkHover?: (text: string | null, fallbackText?: string) => void;
  /** The host must prevent the default menu; native Paste cannot reach a canvas terminal. */
  readonly onContextMenu?: (event: MouseEvent) => void;
  /**
   * Draw typed characters at the cursor before their echo returns while the echo is slow (a terminal on another
   * machine; Perf-R6c, @goat2/client TerminalPredictiveEcho). Nothing is drawn while an IME composes, on the alternate
   * screen, or for keys the host has not yet echoed in the current line (a password prompt).
   */
  readonly predictiveEcho?: boolean;
}

// GOAT 2 adaptation (P3-T TUI hand-off grid, docs/PROVENANCE.md): each live surface by its mount, so the seam can size
// a terminal it is about to open with the same cell metrics and padding a drawer surface fits with.
const surfacesByMount = new WeakMap<Element, GhosttyTerminalSurface>();

/** The grid a surface with mount's cell metrics fits into width x height (CSS px), or null without a live surface. */
export function terminalGridForMount(
  mount: Element,
  width: number,
  height: number,
): { cols: number; rows: number } | null {
  return surfacesByMount.get(mount)?.gridFor(width, height) ?? null;
}

export class GhosttyTerminalSurface {
  private readonly stopObservingI18n: () => void;
  readonly canvas: HTMLCanvasElement;
  readonly input: HTMLTextAreaElement;
  readonly scrollbar: HTMLDivElement;
  /** The in-progress IME composition, shown over the cursor cell; hidden when nothing is composing. */
  readonly preedit: HTMLDivElement;
  /** Typed characters drawn ahead of a slow echo (options.predictiveEcho); null when the option is off. */
  readonly prediction: HTMLDivElement | null;
  /** The drawn grid: the shared PTY grid, clamped per axis to the measured one. */
  cols = 1;
  rows = 1;

  private readonly mount: HTMLElement;
  private measuredCols = 1;
  private measuredRows = 1;
  private sharedGrid: { readonly cols: number; readonly rows: number } | null = null;
  private readonly context: CanvasRenderingContext2D;
  private readonly core: GhosttyTerminalCore;
  private readonly options: GhosttyTerminalSurfaceOptions;
  private visible: boolean;
  private hasSize = false;
  private metrics: GhosttyCellMetrics;
  private fontFamily: string;
  private requestedFontFamily: string | undefined;
  private fontSize: number;
  private fontEpoch = 0;
  private pendingFontEpoch: number | null = null;
  private readonly stopObservingResize: () => void;
  private readonly scrollbarThumb: HTMLDivElement;
  private snapshot: GhosttySnapshot | null = null;
  private frame = 0;
  private synchronizedRenderTimer: number | null = null;
  private cursorTimer: number | null = null;
  private compositionInputToSuppress: string | null = null;
  private compositionSuppressionTimer: number | null = null;
  private cursorOn = true;
  private renderedCursorY: number | null = null;
  private forceFullRender = true;
  private scrollbarDirty = true;
  private scrollbarState: GhosttyScrollbar | null = null;
  private scrollbarPointerId: number | null = null;
  private scrollbarPointerOffset = 0;
  private disposed = false;
  private resizeNotifyTimer: number | null = null;
  private originY = CONTENT_PADDING;
  private mountHeight = 0;
  private selectionEnd: { x: number; y: number } | null = null;
  private selectionAnchorScreen: { x: number; y: number } | null = null;
  private selectionMode: "cell" | "word" | "line" = "cell";
  private selectionBase: {
    start: { x: number; y: number };
    end: { x: number; y: number };
  } | null = null;
  private selectionScrollTimer: number | null = null;
  private selectionScrollDelta = 0;
  private selectionPointer: { x: number; y: number } | null = null;
  private mouseReportingPointerId: number | null = null;
  private mouseReportingButton: number | null = null;
  private linkActivationPointerId: number | null = null;
  private linkActivationLink: TerminalLinkWithRange | null = null;
  private linkActivationValidation: Promise<boolean> | undefined;
  private linkActivationRequestId = 0;
  private linkActivationOrigin: {
    x: number;
    y: number;
    clickCount: number;
  } | null = null;
  private hoveredLink: TerminalLinkWithRange | null = null;
  private hoverPointer: { x: number; y: number } | null = null;
  private linkHoverCandidate: TerminalLinkWithRange | null = null;
  private linkHoverTimer: number | null = null;
  private linkRowStability: Array<{
    row: GhosttySnapshot["rowData"][number];
    changedAt: number;
  }> = [];
  private selectionClickSequence: TerminalSelectionClickSequence | null = null;
  private selectionMoved = false;
  private composing = false;
  private focused = false;
  // MUX-3: while the session reconnects the buffer stays readable, but no keystroke is sent or queued (hollow cursor).
  private inputBlocked = false;
  private readonly outputListeners = new Set<() => void>();
  private resizeNotified = false;
  private canvasConfigured = false;
  private canvasDevicePixelRatio = 0;
  private pendingCanvasConfiguration: {
    readonly width: number;
    readonly height: number;
    readonly ratio: number;
  } | null = null;
  private theme: GhosttyTheme;
  // App capture can hide keydowns, so only encoded presses qualify for Kitty releases.
  private readonly encodedKeyCodes = new Set<string>();
  private pasteShortcutToken = 0;
  // Chromium can deliver native paste after the clipboard read resolves.
  // Suppress its duplicate only for the current shortcut gesture.
  private pasteShortcutGesture: { code: string; readText: string } | null = null;
  private pendingInput: Promise<void> | null = null;
  private cancelPasteYield: (() => void) | null = null;
  private copyShortcutToken = 0;
  private clearSelectionAfterCopy = false;
  private primedCopySelection = "";
  private wheelRemainder = 0;
  private touchScroll: {
    pointerId: number;
    startX: number;
    startY: number;
    lastY: number;
    remainder: number;
    moved: boolean;
  } | null = null;
  private lastMouseMotionData = "";
  private mouseAnyEventTracking = false;
  private dprMedia: MediaQueryList | null = null;
  // Watch reduced motion changes to restart blink cycles that have no remaining timer.
  private readonly reducedMotionMedia = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  private inputLeft = -1;
  private inputTop = -1;
  private readonly predictor: TerminalPredictiveEcho | null;
  private predictionTimer: number | null = null;

  private constructor(
    mount: HTMLElement,
    canvas: HTMLCanvasElement,
    input: HTMLTextAreaElement,
    scrollbar: HTMLDivElement,
    scrollbarThumb: HTMLDivElement,
    preedit: HTMLDivElement,
    context: CanvasRenderingContext2D,
    core: GhosttyTerminalCore,
    metrics: GhosttyCellMetrics,
    fontFamily: string,
    options: GhosttyTerminalSurfaceOptions,
    stopObservingI18n: () => void,
  ) {
    this.stopObservingI18n = stopObservingI18n;
    this.mount = mount;
    this.canvas = canvas;
    this.input = input;
    this.scrollbar = scrollbar;
    this.scrollbarThumb = scrollbarThumb;
    this.preedit = preedit;
    this.context = context;
    this.core = core;
    this.mouseAnyEventTracking = core.isMouseAnyEventTracking();
    this.metrics = metrics;
    this.options = options;
    this.visible = options.visible ?? true;
    this.theme = options.theme;
    this.fontFamily = fontFamily;
    this.requestedFontFamily = options.font?.family;
    this.fontSize = terminalFontSize(options.font?.size);
    this.predictor = options.predictiveEcho === true ? new TerminalPredictiveEcho() : null;
    this.prediction = this.predictor ? createPredictionOverlay(mount) : null;
    this.installEvents();
    // The input is mounted before the core loads, so focus can land before the listeners.
    this.focused = document.activeElement === input;
    this.watchDevicePixelRatio();
    this.reducedMotionMedia?.addEventListener("change", this.onReducedMotionChange);
    document.fonts.addEventListener("loadingdone", this.onFontsLoaded);
    this.stopObservingResize = observeResize(mount, () => this.fit());
  }

  static async create(
    mount: HTMLElement,
    options: GhosttyTerminalSurfaceOptions,
  ): Promise<GhosttyTerminalSurface> {
    const canvas = document.createElement("canvas");
    canvas.className = "block size-full cursor-text";
    canvas.style.touchAction = "pan-x pinch-zoom";
    canvas.setAttribute("aria-hidden", "true");
    const input = document.createElement("textarea");
    input.className = "goat-ghostty-input";
    input.autocapitalize = "off";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.style.cssText =
      "position:absolute;left:4px;top:4px;width:1px;height:1px;opacity:0;padding:0;border:0;resize:none;pointer-events:none;";
    const scrollbar = document.createElement("div");
    scrollbar.className =
      "group absolute top-1 right-px bottom-1 z-1 w-[var(--app-scrollbar-width)] cursor-default touch-none";
    scrollbar.setAttribute("role", "scrollbar");
    scrollbar.setAttribute("aria-orientation", "vertical");
    scrollbar.tabIndex = 0;
    scrollbar.hidden = true;
    const scrollbarThumb = document.createElement("div");
    scrollbarThumb.className =
      "absolute inset-x-px top-0 rounded-[3px] bg-[var(--app-scrollbar-thumb)] transition-[background-color] duration-adjust ease-[ease-out] group-hover:bg-[var(--app-scrollbar-thumb-hover)] group-focus-visible:bg-[var(--app-scrollbar-thumb-hover)]";
    scrollbar.append(scrollbarThumb);
    // IME composition text (Korean syllables, kana, pinyin) is drawn over the cursor cell until it commits;
    // the textarea that receives it stays invisible.
    const preedit = document.createElement("div");
    preedit.className = "goat-ghostty-preedit";
    preedit.setAttribute("aria-hidden", "true");
    preedit.hidden = true;
    preedit.style.cssText =
      "position:absolute;z-index:1;pointer-events:none;white-space:pre;text-decoration:underline;";
    const updateAccessibleNames = () => {
      const english = getI18nSnapshot().locale === DEFAULT_LOCALE;
      input.setAttribute("aria-label", english ? "Terminal input" : t("Terminal input"));
      scrollbar.setAttribute(
        "aria-label",
        english ? "Terminal scrollback" : t("Terminal scrollback"),
      );
    };
    updateAccessibleNames();
    mount.replaceChildren(canvas, input, scrollbar, preedit);
    const context = canvas.getContext("2d", { alpha: options.transparentBackground === true });
    if (!context) throw new Error("Canvas 2D is unavailable");
    context.fillStyle = `rgb(${options.theme.background.r}, ${options.theme.background.g}, ${options.theme.background.b})`;
    const paint = options.transparentBackground ? "clearRect" : "fillRect";
    context[paint](0, 0, canvas.width, canvas.height);
    const stopObservingI18n = subscribeI18n(updateAccessibleNames);
    try {
      const fontSize = terminalFontSize(options.font?.size);
      try {
        // Load bundled fonts before measuring; fallback metrics would size the wrong grid.
        await ensureTerminalSymbolsFont();
      } catch {}
      const fontFamily = await loadTerminalFontFamily(options.font?.family, fontSize);
      const metrics = measureGhosttyCell(context, fontSize, fontFamily);
      const grid = terminalGridSize(
        mount.clientWidth,
        mount.clientHeight,
        metrics,
        CONTENT_PADDING,
      );
      const core = await GhosttyTerminalCore.create(
        grid.cols,
        grid.rows,
        metrics.width,
        metrics.height,
        options.theme,
        options.onData,
      );
      const surface = new GhosttyTerminalSurface(
        mount,
        canvas,
        input,
        scrollbar,
        scrollbarThumb,
        preedit,
        context,
        core,
        metrics,
        fontFamily,
        options,
        stopObservingI18n,
      );
      surface.fit();
      surfacesByMount.set(mount, surface);
      return surface;
    } catch (error) {
      stopObservingI18n();
      throw error;
    }
  }

  setVisible(visible: boolean): void {
    if (this.disposed || this.visible === visible) return;
    this.visible = visible;
    this.cursorOn = true;
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    if (!visible) {
      this.linkActivationRequestId += 1;
      this.clearHoveredLink();
      this.linkRowStability = [];
      this.cancelRender();
      this.setSelectionAutoscroll(0);
      return;
    }
    this.fit();
  }

  write(data: string): void {
    if (this.disposed) return;
    this.core.write(
      data,
      this.synchronizedRenderTimer === null
        ? undefined
        : () => this.cancelSynchronizedRenderTimer(),
    );
    if (this.predictor) {
      this.predictor.noteOutput(data, Date.now());
      // Full-screen programs draw their own echo anywhere on the screen: never predict there.
      if (this.core.isAlternateScreen()) this.predictor.reset();
      this.renderPrediction();
    }
    this.synchronizeMouseTrackingState();
    this.cursorOn = true;
    this.scrollbarDirty = true;
    this.requestRender();
    for (const listener of this.outputListeners) listener();
  }

  resetAndWrite(data: string): void {
    if (this.disposed) return;
    this.cancelSynchronizedRenderTimer();
    this.lastMouseMotionData = "";
    this.core.resetAndWrite(data);
    this.predictor?.reset();
    this.renderPrediction();
    this.synchronizeMouseTrackingState();
    this.cursorOn = true;
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    this.requestRender();
  }

  setTheme(theme: GhosttyTheme): void {
    if (this.disposed) return;
    this.theme = theme;
    this.core.setTheme(theme);
    this.stylePreedit();
    this.stylePrediction();
    this.forceFullRender = true;
    this.requestRender();
  }

  refreshLinkActivation(): void {
    if (this.disposed) return;
    this.refreshHoveredLink();
  }

  async setFont(font: GhosttyTerminalFont): Promise<void> {
    if (this.disposed) return;
    const fontSize = terminalFontSize(font.size);
    // Commit fields with loaded metrics; the epoch makes the newest overlapping call win.
    const epoch = ++this.fontEpoch;
    this.pendingFontEpoch = epoch;
    const fontFamily = await loadTerminalFontFamily(font.family, fontSize);
    if (this.disposed || epoch !== this.fontEpoch) return;
    this.pendingFontEpoch = null;
    this.fontFamily = fontFamily;
    this.requestedFontFamily = font.family;
    this.fontSize = fontSize;
    this.applyFontMetrics();
  }

  private applyFontMetrics(): void {
    this.metrics = measureGhosttyCell(this.context, this.fontSize, this.fontFamily);
    this.core.resize(this.cols, this.rows, this.metrics.width, this.metrics.height);
    this.inputLeft = -1;
    this.inputTop = -1;
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    this.fit();
    this.requestRender();
  }

  private readonly onReducedMotionChange = () => {
    if (this.disposed) return;
    // Restart from render; reduced motion left the steady cursor with no blink timer.
    this.cursorOn = true;
    this.requestRender();
  };

  private readonly onFontsLoaded = () => {
    if (this.disposed) return;
    // Explicit loads validate and apply the newest request; ignore their events for the old face.
    if (this.pendingFontEpoch !== null) return;
    const fontFamily = terminalFontFamily(this.requestedFontFamily);
    if (fontFamily !== this.fontFamily) {
      this.fontFamily = fontFamily;
      this.applyFontMetrics();
      return;
    }
    const metrics = measureGhosttyCell(this.context, this.fontSize, this.fontFamily);
    if (
      metrics.width === this.metrics.width &&
      metrics.height === this.metrics.height &&
      metrics.baseline === this.metrics.baseline
    ) {
      return;
    }
    this.applyFontMetrics();
  };

  resendSize(): void {
    this.resizeNotified = false;
    this.fit();
  }

  /** GOAT 2 adaptation: the grid this surface's fit would measure for a width x height mount. */
  gridFor(width: number, height: number): { cols: number; rows: number } {
    return terminalGridSize(width, height, this.metrics, CONTENT_PADDING);
  }

  fit(): boolean {
    if (this.disposed || !this.visible) return false;
    const width = this.mount.clientWidth;
    const height = this.mount.clientHeight;
    if (width <= 0 || height <= 0) {
      this.hasSize = false;
      this.forceFullRender = true;
      this.cancelRender();
      return false;
    }
    this.hasSize = true;
    const ratio = window.devicePixelRatio || 1;
    const pixelWidth = Math.max(1, Math.round(width * ratio));
    const pixelHeight = Math.max(1, Math.round(height * ratio));
    let shouldRender = false;
    // First fit must install DPR even if backing size matches the canvas default.
    if (
      this.canvas.width !== pixelWidth ||
      this.canvas.height !== pixelHeight ||
      !this.canvasConfigured ||
      this.canvasDevicePixelRatio !== ratio
    ) {
      // A backing-size change clears the canvas. Apply it with the gated paint
      // so a DPR change cannot erase a frame while synchronized output is open.
      this.pendingCanvasConfiguration = { width: pixelWidth, height: pixelHeight, ratio };
      this.forceFullRender = true;
      this.scrollbarDirty = true;
      shouldRender = true;
    } else {
      // A resize can return to the painted size before its queued frame runs.
      this.pendingCanvasConfiguration = null;
    }
    const grid = terminalGridSize(width, height, this.metrics, CONTENT_PADDING);
    this.mountHeight = height;
    // onResize is the only PTY resize channel, so the first successful fit must
    // notify even when the measured grid equals the 1x1 construction sentinel.
    if (
      grid.cols !== this.measuredCols ||
      grid.rows !== this.measuredRows ||
      !this.resizeNotified
    ) {
      this.measuredCols = grid.cols;
      this.measuredRows = grid.rows;
      this.notifyResize();
    }
    if (this.applyGrid()) shouldRender = true;
    // Repaint synchronously before paint so resize never stretches the old backing store.
    if (shouldRender || this.forceFullRender) this.renderFrame();
    return true;
  }

  /**
   * Other clients can share this PTY, so the server owns its grid. Drawing that grid
   * keeps wrapping and cursor positions in step with the PTY. Each axis is clamped to
   * this surface's own fit: the server's grid lags a local resize, and read-only
   * observers never constrain it.
   */
  setSharedGrid(grid: { readonly cols: number; readonly rows: number } | null): void {
    if (this.disposed) return;
    if (this.sharedGrid?.cols === grid?.cols && this.sharedGrid?.rows === grid?.rows) return;
    this.sharedGrid = grid;
    if (this.hasSize && this.applyGrid()) this.requestRender();
  }

  private applyGrid(): boolean {
    const cols = Math.min(this.sharedGrid?.cols ?? this.measuredCols, this.measuredCols);
    const rows = Math.min(this.sharedGrid?.rows ?? this.measuredRows, this.measuredRows);
    if (cols === this.cols && rows === this.rows) return false;
    this.cols = cols;
    this.rows = rows;
    this.core.resize(cols, rows, this.metrics.width, this.metrics.height);
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    return true;
  }

  /**
   * The local grid reflows immediately, but the PTY only hears about settled
   * dimensions: notifying on every drag step makes the shell reprint its
   * prompt mid-drag, which reads as jitter.
   */
  private notifyResize(): void {
    this.resizeNotified = true;
    if (this.resizeNotifyTimer !== null) window.clearTimeout(this.resizeNotifyTimer);
    this.resizeNotifyTimer = window.setTimeout(() => {
      this.resizeNotifyTimer = null;
      if (!this.disposed) this.options.onResize(this.measuredCols, this.measuredRows);
    }, 150);
  }

  // Flush on release so immediate typing reaches a shell with the settled width.
  private readonly onWindowPointerRelease = () => {
    if (this.disposed || this.resizeNotifyTimer === null) return;
    this.fit();
    if (this.resizeNotifyTimer === null) return;
    window.clearTimeout(this.resizeNotifyTimer);
    this.resizeNotifyTimer = null;
    this.options.onResize(this.measuredCols, this.measuredRows);
  };

  focus(): void {
    if (this.disposed || !this.visible) return;
    this.input.focus({ preventScroll: true });
  }

  /** Claims before reading; later shortcut or native pastes supersede the pending read. */
  async pasteFromClipboard(
    readText: () => Promise<string>,
    isCurrent: () => boolean = () => true,
  ): Promise<void> {
    const token = ++this.pasteShortcutToken;
    const text = await readText();
    if (this.disposed || this.pasteShortcutToken !== token || !isCurrent()) return;
    this.pasteShortcutToken += 1;
    if (text.length === 0) return;
    return this.sendPaste(text, true);
  }

  /** UTF-16 code units from start whose UTF-8 encoding fits one paste chunk, keeping surrogate pairs whole. */
  private static pasteChunkEnd(text: string, start: number): number {
    pasteChunkBuffer ??= new Uint8Array(PASTE_CHUNK_BYTES);
    const { read } = pasteChunkEncoder.encodeInto(
      text.slice(start, start + PASTE_CHUNK_BYTES),
      pasteChunkBuffer,
    );
    let end = start + Math.max(read, 1);
    const last = text.charCodeAt(end - 1);
    if (end < text.length && end - start > 1 && last >= 0xd800 && last <= 0xdbff) end--;
    return end;
  }

  private sendPaste(text: string, skipEmpty = false): Promise<void> | void {
    if (this.inputBlocked) return;
    // A paste can hold Enter and reach a prompt that does not echo: it ends the predicted echo's line of trust.
    this.resetPrediction();
    if (text.length <= PASTE_CHUNK_BYTES && GhosttyTerminalSurface.pasteChunkEnd(text, 0) === text.length) {
      const encoded = this.core.encodePaste(text);
      if (!skipEmpty || encoded.length > 0) return this.orderInput(() => this.options.onData(encoded));
      return;
    }
    // Freeze the mode at acceptance, even if PTY output changes it between chunks.
    const bracketed = this.core.isBracketedPaste();
    return this.queueInput(async () => {
      const chunks: string[] = [];
      for (let start = 0; start < text.length;) {
        // Start in a new task and give the browser another input and paint opportunity
        // between chunks. Message tasks, unlike timers, are not throttled in a hidden tab.
        await this.yieldPasteChunk();
        if (this.disposed) return;

        const end = GhosttyTerminalSurface.pasteChunkEnd(text, start);
        const encoded = this.core.encodePaste(text.slice(start, end), bracketed);
        // Keep libghostty's byte transformations and the single outer bracket pair.
        chunks.push(
          bracketed
            ? encoded.slice(
                start === 0 ? 0 : PASTE_START_LENGTH,
                end === text.length ? undefined : -PASTE_END_LENGTH,
              )
            : encoded,
        );
        start = end;
      }
      // Hand off one complete paste to the existing transport queue. Disposing
      // during encoding cannot leave the PTY with a partial bracketed paste.
      const encoded = chunks.join("");
      if (!skipEmpty || encoded.length > 0) this.options.onData(encoded);
    });
  }

  private yieldPasteChunk(): Promise<void> {
    return new Promise<void>((resolve) => {
      const channel = new MessageChannel();
      const done = () => {
        channel.port1.onmessage = null;
        channel.port1.close();
        this.cancelPasteYield = null;
        resolve();
      };
      channel.port1.onmessage = done;
      this.cancelPasteYield = done;
      channel.port2.postMessage(null);
    });
  }

  // While a paste is encoding, input waits behind it. A synchronous v1 encode left
  // the same order, and a synchronous failure still reaches the event's caller.
  private readonly orderInput = (send: () => void | Promise<void>): Promise<void> | void =>
    this.pendingInput === null ? send() : this.queueInput(send);

  private sendInput(data: string): void {
    // Anything but a typed key (a composition commit, a focus, mouse or wheel report) ends the predicted echo's line of
    // trust (Perf-R6c): the next key waits for its own echo again.
    this.resetPrediction();
    this.writeInput(data);
  }

  private writeInput(data: string): void {
    if (this.inputBlocked) return;
    reportInputFailure(this.orderInput(() => this.options.onData(data)));
  }

  /** Typed text and keys: the echo predictor sees them before they leave (Perf-R6c). */
  private sendTyped(data: string): void {
    if (this.predictor && !this.inputBlocked) {
      this.predictor.noteInput(data, Date.now());
      this.renderPrediction();
    }
    this.writeInput(data);
  }

  private resetPrediction(): void {
    if (!this.predictor) return;
    this.predictor.reset();
    this.renderPrediction();
  }

  /**
   * Shows the predicted echo over the cursor cell, or hides it. A timer runs only while characters wait for their echo,
   * to drop them when it is overdue.
   */
  private renderPrediction(): void {
    const predictor = this.predictor;
    const prediction = this.prediction;
    if (!predictor || !prediction) return;
    if (this.predictionTimer !== null) {
      window.clearTimeout(this.predictionTimer);
      this.predictionTimer = null;
    }
    const text = this.composing || this.inputBlocked || this.disposed ? "" : predictor.predicted;
    if (text.length === 0) {
      if (!prediction.hidden) {
        prediction.hidden = true;
        prediction.textContent = "";
      }
    } else {
      prediction.textContent = text;
      prediction.hidden = false;
      this.stylePrediction();
    }
    const deadline = this.disposed ? null : predictor.deadline;
    if (deadline === null) return;
    this.predictionTimer = window.setTimeout(() => {
      this.predictionTimer = null;
      predictor.expire(Date.now());
      this.renderPrediction();
    }, Math.max(0, deadline - Date.now()));
  }

  /** Places the predicted echo on the cursor cell in the terminal's font, dimmed so it reads as not yet confirmed. */
  private stylePrediction(): void {
    const prediction = this.prediction;
    if (!prediction || prediction.hidden) return;
    const style = prediction.style;
    const { foreground, background } = this.theme;
    style.left = this.input.style.left;
    style.top = this.input.style.top;
    style.font = `${this.fontSize}px ${this.fontFamily}`;
    style.lineHeight = `${this.metrics.height}px`;
    style.color = `rgba(${foreground.r}, ${foreground.g}, ${foreground.b}, 0.6)`;
    style.backgroundColor = `rgb(${background.r}, ${background.g}, ${background.b})`;
  }

  /** MUX-3: blocks keystrokes and pastes (dropped, never queued) and draws the cursor hollow; reading and copying work. */
  setInputBlocked(blocked: boolean): void {
    if (this.inputBlocked === blocked) return;
    this.inputBlocked = blocked;
    if (blocked) this.predictor?.reset();
    this.renderPrediction();
    this.forceFullRender = true;
    this.requestRender();
  }

  /** MUX-3: sends already-encoded input (a chat code block's paste) behind any typed input; false when refused now.
   * requireBracketedPaste: the data relies on DEC mode 2004, so it is dropped if the program turned the mode off before
   * it dispatches (a queue behind a long paste). Blocked input is re-checked at dispatch too (queueInput). */
  sendEncodedInput(data: string, requireBracketedPaste = false): boolean {
    if (this.disposed || this.inputBlocked || data.length === 0) return false;
    if (requireBracketedPaste && !this.core.isBracketedPaste()) return false;
    this.resetPrediction();
    reportInputFailure(this.orderInput(() => {
      if (requireBracketedPaste && !this.core.isBracketedPaste()) return;
      return this.options.onData(data);
    }));
    return true;
  }

  /** MUX-3: input is paused (reconnecting or machine offline): every write path checks this. */
  isInputBlocked(): boolean {
    return this.inputBlocked;
  }

  /** MUX-3: the program enabled bracketed paste (DEC mode 2004). */
  isBracketedPaste(): boolean {
    return this.core.isBracketedPaste();
  }

  /** MUX-3: runs after each output write is applied (the smart scroll lock reads isAtBottom then). */
  onOutput(listener: () => void): () => void {
    this.outputListeners.add(listener);
    return () => { this.outputListeners.delete(listener); };
  }

  private queueInput(send: () => void | Promise<void>): Promise<void> {
    const sent = (this.pendingInput ?? Promise.resolve()).then(() => {
      // GOAT 2 (MUX-3): input that waited behind a paste is dropped, never sent, once input was blocked meanwhile.
      if (!this.disposed && !this.inputBlocked) return send();
    });
    const tail = sent.catch(() => { /* The sender still receives the failure. */ });
    this.pendingInput = tail;
    void tail.then(() => {
      if (this.pendingInput === tail) this.pendingInput = null;
    });
    return sent;
  }

  // The terminal selection is the only browser-readable PRIMARY-like buffer.
  private pasteTerminalSelection(): void {
    const selection = this.getSelection();
    if (selection.length === 0) return;
    void this.pasteFromClipboard(() => Promise.resolve(selection));
  }

  hasSelection(): boolean {
    return this.core.selectionText().length > 0;
  }

  getSelection(): string {
    return this.core.selectionText();
  }

  /** An upper bound on the selection's size, read without formatting its text. */
  getSelectionCellCount(): number {
    const range = this.core.selectionRange();
    return range ? (Math.abs(range.end.y - range.start.y) + 1) * this.cols : 0;
  }

  selectAll(): void {
    this.linkActivationRequestId += 1;
    this.clearPrimedCopy();
    const range = this.core.selectAll();
    this.selectionAnchorScreen = range?.start ?? null;
    this.selectionEnd = range ? this.core.screenPointToViewport(range.end.x, range.end.y) : null;
    this.selectionMode = "cell";
    this.selectionBase = null;
    this.setSelectionAutoscroll(0);
    this.options.onSelectionChange();
    this.forceFullRender = true;
    this.requestRender();
  }

  getSelectionPosition(): GhosttySelectionPosition | null {
    // Ask Ghostty rather than the gesture's coordinates, which go stale once
    // output scrolls the selected rows (alternate screen, scrollback pruning).
    const range = this.hasSelection() ? this.core.selectionRange() : null;
    if (!range) return null;
    const { start, end } = range;
    const before = start.y < end.y || (start.y === end.y && start.x <= end.x);
    return before ? { start, end } : { start: end, end: start };
  }

  clearSelection({ source = "user" }: { source?: "user" | "output" } = {}): void {
    if (source === "user") this.linkActivationRequestId += 1;
    this.clearPrimedCopy();
    this.core.clearSelection();
    this.selectionEnd = null;
    this.selectionAnchorScreen = null;
    this.selectionMode = "cell";
    this.selectionBase = null;
    this.setSelectionAutoscroll(0);
    this.options.onSelectionChange();
    // Selection highlights span rows Ghostty may not mark dirty for this change.
    this.forceFullRender = true;
    this.requestRender();
  }

  scrollToBottom(): void {
    this.core.scrollToBottom();
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    this.requestRender();
  }

  isAtBottom(): boolean {
    return this.core.isViewportActive();
  }

  isAlternateScreen(): boolean {
    return this.core.isAlternateScreen();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (surfacesByMount.get(this.mount) === this) surfacesByMount.delete(this.mount);
    this.cancelPasteYield?.();
    this.clearHoveredLink();
    this.stopObservingResize();
    this.stopObservingI18n();
    document.fonts.removeEventListener("loadingdone", this.onFontsLoaded);
    this.dprMedia?.removeEventListener("change", this.onDevicePixelRatioChange);
    this.dprMedia = null;
    this.reducedMotionMedia?.removeEventListener("change", this.onReducedMotionChange);
    if (this.selectionScrollTimer !== null) window.clearInterval(this.selectionScrollTimer);
    if (this.resizeNotifyTimer !== null) {
      window.clearTimeout(this.resizeNotifyTimer);
      this.resizeNotifyTimer = null;
      this.options.onResize(this.measuredCols, this.measuredRows);
    }
    this.cancelRender();
    if (this.compositionSuppressionTimer !== null) {
      window.clearTimeout(this.compositionSuppressionTimer);
    }
    this.removeEvents();
    this.core.dispose();
    this.preedit.remove();
    if (this.predictionTimer !== null) window.clearTimeout(this.predictionTimer);
    this.predictionTimer = null;
    this.prediction?.remove();
    if (
      this.canvas.parentElement === this.mount ||
      this.input.parentElement === this.mount ||
      this.scrollbar.parentElement === this.mount
    ) {
      this.canvas.remove();
      this.input.remove();
      this.scrollbar.remove();
    }
  }

  private readonly onKeyDown = (event: KeyboardEvent) => {
    // A consumed repeat still owes the original encoded press a release.
    if (!event.repeat) this.encodedKeyCodes.delete(event.code);
    // The drawer writes some shortcuts itself from beforeKey; they keep their place behind a pending paste.
    if (
      isTerminalAltGraphText(event) ||
      !withTerminalInputOrder(this.orderInput, () => this.options.beforeKey(event))
    ) {
      return;
    }
    // IME candidates belong to the textarea, even if the key also resembles
    // a local shortcut. Safari signals the initial composition with code 229.
    if (isTerminalCompositionKey(event, this.composing)) {
      return;
    }
    const mac = isMacPlatform(navigator.platform);
    const primaryModifier = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    const selectAllShortcut =
      resolveEventKeys(event).has("a") &&
      primaryModifier &&
      !event.altKey &&
      (mac ? !event.shiftKey : event.shiftKey);
    if (selectAllShortcut) {
      event.preventDefault();
      event.stopPropagation();
      this.selectAll();
      return;
    }
    const pageHistory =
      event.shiftKey &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      (event.key === "PageUp" || event.key === "PageDown");
    const jumpHistory =
      event.shiftKey &&
      !event.altKey &&
      primaryModifier &&
      (event.key === "Home" || event.key === "End");
    if ((pageHistory || jumpHistory) && !this.core.isAlternateScreen()) {
      const state = this.readScrollbarState();
      if (state !== null) {
        event.preventDefault();
        event.stopPropagation();
        const delta =
          event.key === "Home"
            ? -state.offset
            : event.key === "End"
              ? state.total - state.len - state.offset
              : Math.max(1, state.len) * (event.key === "PageUp" ? -1 : 1);
        this.scrollViewport(delta);
        return;
      }
    }
    if (isTerminalCopyShortcut(event) && this.hasSelection()) {
      // WebKit can omit copy without DOM selection. Ctrl+Shift+C and Ctrl+Insert need synthesized copy events.
      const selection = this.getSelection();
      this.primeCopy(selection);
      if (event.shiftKey || event.key.toLowerCase() === "insert") {
        event.preventDefault();
        document.execCommand("copy");
      } else {
        // Clear after plain non-mac Ctrl+C so the next press sends SIGINT.
        this.clearSelectionAfterCopy = !event.shiftKey && !isMacPlatform(navigator.platform);
        const clipboard = navigator.clipboard;
        if (typeof clipboard?.writeText === "function") {
          // Defer fallback writes until native copy can claim the token; browsers may omit copy events.
          const token = ++this.copyShortcutToken;
          void Promise.resolve().then(() => {
            if (this.disposed || this.copyShortcutToken !== token) return;
            void clipboard.writeText(selection).then(
              () => {
                if (this.disposed || this.copyShortcutToken !== token) return;
                if (this.clearSelectionAfterCopy) {
                  this.clearSelectionAfterCopy = false;
                  this.clearSelection();
                }
              },
              () => {
                if (this.copyShortcutToken === token) {
                  this.clearSelectionAfterCopy = false;
                }
              },
            );
          });
        }
      }
      return;
    }
    const copyChord =
      primaryModifier &&
      !event.altKey &&
      (mac ? !event.shiftKey : event.shiftKey || event.key.toLowerCase() === "insert");
    if (copyChord && isTerminalCopyShortcut(event)) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (isTerminalPasteShortcut(event)) {
      const gesture = { code: event.code, readText: "" };
      this.pasteShortcutGesture = gesture;
      const clipboard = navigator.clipboard;
      if (typeof clipboard?.readText === "function") {
        // Keep native paste available if the read is denied. The token drops
        // a late read; the gesture drops a native duplicate when the read wins.
        const token = ++this.pasteShortcutToken;
        void clipboard.readText().then(
          (text) => {
            if (this.disposed || this.pasteShortcutToken !== token) return;
            this.pasteShortcutToken += 1;
            if (text.length === 0) return;
            if (this.pasteShortcutGesture === gesture) gesture.readText = text;
            return this.sendPaste(text);
          },
          () => {},
        );
      }
      return;
    }
    this.clearPrimedCopy();
    const data = this.core.encodeKey(event);
    if (data.length === 0) return;
    this.encodedKeyCodes.add(event.code);
    event.preventDefault();
    event.stopPropagation();
    this.sendTyped(data);
  };

  private readonly onKeyUp = (event: KeyboardEvent) => {
    // macOS can omit V keyup while Command is held.
    if (
      event.code === this.pasteShortcutGesture?.code ||
      event.key === "Meta" ||
      event.key === "Control" ||
      event.key === "Shift"
    ) {
      this.pasteShortcutGesture = null;
    }
    if (!this.encodedKeyCodes.delete(event.code)) return;
    if (isTerminalCompositionKey(event, this.composing)) {
      return;
    }
    // Ghostty emits release codes only for Kitty report-event-types sessions.
    const data = this.core.encodeKey(event, "release");
    if (data.length === 0) return;
    event.preventDefault();
    event.stopPropagation();
    this.sendInput(data);
  };

  // A release elsewhere must not leave a press for a later app shortcut to inherit.
  private readonly onWindowKeyUp = (event: KeyboardEvent) => {
    if (event.composedPath().includes(this.input)) return;
    this.encodedKeyCodes.delete(event.code);
  };

  // A fresh press proves a release was missed; repeats can span a focus round trip.
  private readonly onWindowKeyDown = (event: KeyboardEvent) => {
    if (!event.repeat) this.encodedKeyCodes.delete(event.code);
  };

  private readonly onFocus = () => {
    this.setFocused(true);
    this.cursorOn = true;
    this.requestRender();
  };

  private readonly onBlur = () => {
    this.setFocused(false);
    this.pasteShortcutGesture = null;
    // An IME may never send compositionend when focus leaves mid-syllable; a composition
    // left open would hold every later key as IME input, so it ends here with its text.
    if (this.composing) {
      this.composing = false;
      this.input.value = "";
    }
    this.hidePreedit();
    this.refreshHoveredLink();
    this.cursorOn = true;
    this.requestRender();
  };

  // DOM focus events can repeat without a change; report only real transitions.
  private setFocused(focused: boolean): void {
    if (this.focused === focused) return;
    this.focused = focused;
    const data = this.core.encodeFocus(focused);
    if (data.length > 0) this.sendInput(data);
  }

  private readonly onDevicePixelRatioChange = () => {
    this.watchDevicePixelRatio();
    this.fit();
  };

  private watchDevicePixelRatio(): void {
    this.dprMedia?.removeEventListener("change", this.onDevicePixelRatioChange);
    // Resolution queries track only their initial ratio; re-arm after every change.
    this.dprMedia = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    this.dprMedia.addEventListener("change", this.onDevicePixelRatioChange);
  }

  private primeCopy(selection: string): void {
    this.primedCopySelection = selection;
    primeTerminalCopyInput(this.input, selection);
  }

  private clearPrimedCopy(): void {
    clearPrimedTerminalCopyInput(this.input, this.primedCopySelection);
    this.primedCopySelection = "";
  }

  private readonly onCopyEvent = (event: ClipboardEvent) => {
    const selection = this.hasSelection() ? this.getSelection() : this.input.value;
    // Menu Copy skips keydown; prime the textarea even without clipboardData for the native action.
    this.primeCopy(selection);
    const result = applyTerminalCopyEvent(selection, event.clipboardData);
    if (result.preventDefault) event.preventDefault();
    if (result.claimWriteFallback) {
      // Native copy wrote successfully; invalidate writeText so it cannot overwrite a later copy.
      this.copyShortcutToken += 1;
      if (this.clearSelectionAfterCopy) {
        this.clearSelectionAfterCopy = false;
        this.clearSelection();
      }
    }
  };

  private readonly onPaste = (event: ClipboardEvent) => {
    // Default textarea insertion would bypass bracketed-paste encoding through onInput.
    event.preventDefault();
    const data = event.clipboardData?.getData("text/plain") ?? "";
    if (data.length === 0) return;
    if (data === this.pasteShortcutGesture?.readText) {
      // The shortcut's clipboard read already sent this paste.
      this.pasteShortcutGesture = null;
      return;
    }
    // The native paste won the race with actual text; a pending clipboard read
    // must not double. An empty native paste leaves the read as the only path.
    this.pasteShortcutToken += 1;
    reportInputFailure(this.sendPaste(data));
  };

  private readonly onCompositionStart = () => {
    this.clearPrimedCopy();
    this.clearCompositionInputSuppression();
    this.composing = true;
    // An IME composition owns the cursor cell: no predicted echo while it composes, and none carried past it.
    this.resetPrediction();
  };

  private readonly onCompositionUpdate = (event: CompositionEvent) => {
    const text = event.data ?? "";
    if (text.length === 0) {
      this.hidePreedit();
      return;
    }
    this.preedit.textContent = text;
    this.stylePreedit();
    this.preedit.hidden = false;
  };

  private readonly onCompositionEnd = (event: CompositionEvent) => {
    this.composing = false;
    this.hidePreedit();
    const data = this.input.value || event.data;
    // A commit is never predicted, even an ASCII one: sendInput ends the line of trust.
    if (data.length > 0) this.sendInput(data);
    this.input.value = "";
    this.compositionInputToSuppress = data;
    this.compositionSuppressionTimer = window.setTimeout(() => {
      this.compositionInputToSuppress = null;
      this.compositionSuppressionTimer = null;
    }, 100);
  };

  private readonly onInput = (event: Event) => {
    const inputEvent = event as InputEvent;
    if (this.composing || inputEvent.isComposing) return;
    const data = this.input.value || inputEvent.data || "";
    if (data === this.compositionInputToSuppress && isTerminalCompositionCommitInput(inputEvent)) {
      this.clearCompositionInputSuppression();
      this.input.value = "";
      return;
    }
    this.clearCompositionInputSuppression();
    if (data.length > 0) this.sendTyped(data);
    this.input.value = "";
  };

  private clearCompositionInputSuppression(): void {
    if (this.compositionSuppressionTimer !== null) {
      window.clearTimeout(this.compositionSuppressionTimer);
      this.compositionSuppressionTimer = null;
    }
    this.compositionInputToSuppress = null;
  }

  private hidePreedit(): void {
    if (this.preedit.hidden && !this.preedit.textContent) return;
    this.preedit.hidden = true;
    this.preedit.textContent = "";
  }

  /** Places the composition on the cursor cell, in the terminal's font and colors. */
  private stylePreedit(): void {
    if (this.preedit.hidden && !this.preedit.textContent) return;
    const style = this.preedit.style;
    const { foreground, background } = this.theme;
    style.left = this.input.style.left;
    style.top = this.input.style.top;
    style.font = `${this.fontSize}px ${this.fontFamily}`;
    style.lineHeight = `${this.metrics.height}px`;
    style.color = `rgb(${foreground.r}, ${foreground.g}, ${foreground.b})`;
    style.backgroundColor = `rgb(${background.r}, ${background.g}, ${background.b})`;
  }

  private readonly onPointerDown = (event: PointerEvent) => {
    this.linkActivationRequestId += 1;
    if (event.pointerType === "touch") {
      event.preventDefault();
      if (!event.isPrimary || this.touchScroll !== null) return;
      this.touchScroll = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        lastY: event.clientY,
        remainder: 0,
        moved: false,
      };
      this.clearHoveredLink();
      this.canvas.setPointerCapture(event.pointerId);
      return;
    }
    this.focus();
    if (shouldReportTerminalMouse(this.core.isMouseTracking(), event)) {
      const button = ghosttyMouseButton(event.button);
      if (button === null) return;
      event.preventDefault();
      event.stopPropagation();
      this.clearHoveredLink("default");
      this.mouseReportingPointerId = event.pointerId;
      this.mouseReportingButton = button;
      this.sendMouse("press", button, event);
      this.canvas.setPointerCapture(event.pointerId);
      return;
    }
    if (event.button === 1 && isMiddleClickPastePlatform()) {
      // Keep pointerdown uncancelled so compatibility mousedown activates the split pane.
      if (
        (window.goat2Desktop?.getPrimaryPasteEnabled?.() ??
          window.desktopBridge?.getPrimaryPasteEnabled?.()) !== false
      ) {
        this.pasteTerminalSelection();
      }
      return;
    }
    if (!isTerminalPrimaryPress(event)) return;
    const clickCount = this.recordSelectionClick(event);
    const link = this.linkAt(event.clientX, event.clientY, true);
    if (link && !event.shiftKey && clickCount === 1) {
      event.preventDefault();
      event.stopPropagation();
      this.linkActivationPointerId = event.pointerId;
      this.linkActivationLink = link;
      this.linkActivationValidation = this.validateLink(link.text);
      this.linkActivationOrigin = {
        x: event.clientX,
        y: event.clientY,
        clickCount,
      };
      this.canvas.setPointerCapture(event.pointerId);
      return;
    }
    this.clearHoveredLink();
    this.beginSelection(event, clickCount);
    this.canvas.setPointerCapture(event.pointerId);
  };

  private recordSelectionClick(
    event: Pick<PointerEvent, "clientX" | "clientY" | "timeStamp">,
  ): number {
    this.selectionClickSequence = advanceTerminalSelectionClickSequence(
      this.selectionClickSequence,
      event,
    );
    return this.selectionClickSequence.count;
  }

  private beginSelection(event: { clientX: number; clientY: number }, clickCount: number): void {
    const cell = this.cellAt(event.clientX, event.clientY);
    this.selectionMoved = false;
    this.selectionMode = clickCount >= 3 ? "line" : clickCount === 2 ? "word" : "cell";
    const range =
      this.selectionMode === "line"
        ? this.core.selectLine(cell.x, cell.y)
        : this.selectionMode === "word"
          ? this.core.selectWord(cell.x, cell.y)
          : null;
    if (range) {
      this.selectionBase = range.screen;
      this.selectionEnd = range.viewport.end;
      this.selectionAnchorScreen = range.screen.start;
      this.options.onSelectionChange();
    } else {
      this.selectionMode = "cell";
      this.selectionBase = null;
      this.selectionEnd = cell;
      const screen = this.core.viewportPointToScreen(cell.x, cell.y);
      this.selectionAnchorScreen = screen;
      if (screen) {
        this.core.setSelection({ ...screen, tag: 2 }, { ...screen, tag: 2 });
      } else {
        this.core.setSelection(cell, cell);
      }
    }
    this.forceFullRender = true;
    this.requestRender();
  }

  private readonly onPointerMove = (event: PointerEvent) => {
    if (event.pointerType === "touch") {
      const touch = this.touchScroll;
      if (touch?.pointerId !== event.pointerId) return;
      event.preventDefault();
      touch.moved ||=
        Math.hypot(event.clientX - touch.startX, event.clientY - touch.startY) >
        TERMINAL_LINK_DRAG_THRESHOLD_PX;
      if (!touch.moved) return;
      const delta = terminalWheelDeltaRows(
        { deltaY: touch.lastY - event.clientY, deltaMode: 0 },
        this.metrics.height,
        this.rows,
        touch.remainder,
      );
      touch.lastY = event.clientY;
      touch.remainder = delta.remainder;
      this.scrollRows(delta.rows, event);
      return;
    }
    if (this.linkActivationPointerId === event.pointerId) {
      const origin = this.linkActivationOrigin;
      if (
        origin === null ||
        Math.hypot(event.clientX - origin.x, event.clientY - origin.y) <=
          TERMINAL_LINK_DRAG_THRESHOLD_PX
      ) {
        return;
      }
      this.linkActivationPointerId = null;
      this.linkActivationLink = null;
      this.linkActivationValidation = undefined;
      this.linkActivationOrigin = null;
      this.clearHoveredLink();
      this.beginSelection(
        {
          clientX: origin.x,
          clientY: origin.y,
        },
        origin.clickCount,
      );
    }
    // Only DEC 1003 reports hover motion without a captured pressed button.
    const anyEventTracking = this.synchronizeMouseTrackingState();
    if (
      this.mouseReportingPointerId === event.pointerId ||
      shouldReportTerminalMouse(anyEventTracking, event)
    ) {
      event.preventDefault();
      this.hoverPointer = { x: event.clientX, y: event.clientY };
      this.setHoveredLink(null);
      this.canvas.style.cursor = "default";
      this.sendMouse("motion", this.buttonFromButtons(event.buttons), event);
      return;
    }
    this.lastMouseMotionData = "";
    if (!this.selectionAnchorScreen || !this.canvas.hasPointerCapture(event.pointerId)) {
      this.updateHoverCursor(event);
      return;
    }
    this.clearHoveredLink();
    this.selectionPointer = { x: event.clientX, y: event.clientY };
    const bounds = this.canvas.getBoundingClientRect();
    const top = Math.max(bounds.top, 0) + CONTENT_PADDING;
    const bottom = Math.min(bounds.bottom, window.innerHeight) - CONTENT_PADDING;
    this.setSelectionAutoscroll(terminalSelectionAutoscrollRows(event.clientY, top, bottom));
    const cell = this.cellAt(event.clientX, event.clientY);
    if (cell.x === this.selectionEnd?.x && cell.y === this.selectionEnd.y) return;
    this.extendSelectionTo(event.clientX, event.clientY);
  };

  private extendSelectionTo(clientX: number, clientY: number): void {
    if (this.selectionAnchorScreen === null) return;
    // Ghostty moves its selection with output; keep the drag on those rows too.
    const anchorScreen = this.core.selectionRange()?.start;
    if (!anchorScreen) return;
    const rowDelta = anchorScreen.y - this.selectionAnchorScreen.y;
    if (this.selectionBase && rowDelta !== 0) {
      const { start, end } = this.selectionBase;
      this.selectionBase = {
        start: { x: start.x, y: start.y + rowDelta },
        end: { x: end.x, y: end.y + rowDelta },
      };
    }
    const cell = this.cellAt(clientX, clientY);
    this.selectionMoved = true;
    this.selectionEnd = cell;
    const range =
      this.selectionMode === "line"
        ? this.core.selectLine(cell.x, cell.y)
        : this.selectionMode === "word"
          ? this.core.selectWord(cell.x, cell.y)
          : null;
    const cellScreen = this.core.viewportPointToScreen(cell.x, cell.y);
    if (cellScreen === null) return;
    const base = this.selectionBase;
    const beforeBase =
      base !== null &&
      (cellScreen.y < base.start.y ||
        (cellScreen.y === base.start.y && cellScreen.x < base.start.x));
    const anchor = base === null ? anchorScreen : beforeBase ? base.end : base.start;
    const end = range === null ? cellScreen : beforeBase ? range.screen.start : range.screen.end;
    this.selectionAnchorScreen = anchor;
    this.core.setSelection({ ...anchor, tag: 2 }, { ...end, tag: 2 });
    this.options.onSelectionChange();
    this.forceFullRender = true;
    this.requestRender();
  }

  private setSelectionAutoscroll(delta: number): void {
    this.selectionScrollDelta = delta;
    if (delta === 0) {
      if (this.selectionScrollTimer !== null) {
        window.clearInterval(this.selectionScrollTimer);
        this.selectionScrollTimer = null;
      }
      return;
    }
    if (this.selectionScrollTimer !== null) return;
    this.selectionScrollTimer = window.setInterval(() => {
      if (this.disposed || this.selectionScrollDelta === 0) return;
      this.scrollViewport(this.selectionScrollDelta);
      const pointer = this.selectionPointer;
      if (pointer) this.extendSelectionTo(pointer.x, pointer.y);
    }, 80);
  }

  private updateHoverCursor(event: PointerEvent): void {
    this.hoverPointer = { x: event.clientX, y: event.clientY };
    this.refreshHoveredLink();
  }

  private readonly onPointerLeave = () => {
    this.lastMouseMotionData = "";
    this.clearHoveredLink();
  };

  private clearHoveredLink(cursor = ""): void {
    this.hoverPointer = null;
    this.updateLinkHover(null);
    this.setHoveredLink(null);
    this.canvas.style.cursor = cursor;
  }

  private refreshHoveredLink(): void {
    const pointer = this.hoverPointer;
    const link = pointer ? this.findLinkAt(pointer.x, pointer.y) : null;
    this.updateLinkHover(link);
    this.setHoveredLink(link && this.activatableLink(link));
  }

  private updateLinkHover(link: TerminalLinkWithRange | null): void {
    if (!this.options.onLinkHover) return;
    if (link ? isSameTerminalLink(link, this.linkHoverCandidate) : this.linkHoverCandidate === null)
      return;
    this.linkHoverCandidate = link;
    if (this.linkHoverTimer !== null) {
      window.clearTimeout(this.linkHoverTimer);
      this.linkHoverTimer = null;
    }
    this.options.onLinkHover(null);
    if (link !== null) {
      const now = performance.now();
      let changedAt = 0;
      for (let y = link.range.start.y; y <= link.range.end.y; y++) {
        changedAt = Math.max(changedAt, this.linkRowStability[y]?.changedAt ?? now);
      }
      const delay = Math.max(0, TERMINAL_LINK_HOVER_DELAY_MS - (now - changedAt));
      const report = () =>
        link.fallback
          ? this.options.onLinkHover?.(link.text, link.fallback.text)
          : this.options.onLinkHover?.(link.text);
      if (delay === 0) {
        report();
        return;
      }
      this.linkHoverTimer = window.setTimeout(() => {
        this.linkHoverTimer = null;
        report();
      }, delay);
    }
  }

  private updateLinkRowStability(reset: boolean): void {
    if (!this.options.onLinkHover || !this.snapshot) return;
    if (reset) {
      this.updateLinkHover(null);
      this.linkRowStability = [];
    }
    const now = performance.now();
    this.snapshot.rowData.forEach((row, y) => {
      const previous = this.linkRowStability[y]?.row;
      if (
        !previous ||
        previous.text !== row.text ||
        previous.cells.length !== row.cells.length ||
        previous.isWrapContinuation !== row.isWrapContinuation ||
        previous.wrapsToNext !== row.wrapsToNext
      )
        this.linkRowStability[y] = { row, changedAt: now };
    });
    this.linkRowStability.length = this.snapshot.rows;
  }

  private setHoveredLink(link: TerminalLinkWithRange | null): void {
    const previous = this.hoveredLink;
    const unchanged =
      previous?.text === link?.text &&
      previous?.range.start.x === link?.range.start.x &&
      previous?.range.start.y === link?.range.start.y &&
      previous?.range.end.x === link?.range.end.x &&
      previous?.range.end.y === link?.range.end.y;
    this.canvas.style.cursor = link ? "pointer" : "";
    if (unchanged) return;
    this.hoveredLink = link;
    this.forceFullRender = true;
    this.requestRender();
  }

  private readonly onPointerUp = (event: PointerEvent) => {
    if (event.pointerType === "touch") {
      const touch = this.touchScroll;
      if (touch?.pointerId !== event.pointerId) return;
      this.touchScroll = null;
      event.preventDefault();
      if (this.canvas.hasPointerCapture(event.pointerId)) {
        this.canvas.releasePointerCapture(event.pointerId);
      }
      if (event.type === "pointercancel" || touch.moved) return;
      this.focus();
      if (shouldReportTerminalMouse(this.core.isMouseTracking(), event)) {
        this.sendMouse("press", ghosttyMouseButton(0), event);
        this.sendMouse("release", ghosttyMouseButton(0), event);
      } else {
        const link = this.linkAt(event.clientX, event.clientY, true);
        if (link) this.activateLink(link, event);
        else this.clearSelection();
      }
      return;
    }
    this.setSelectionAutoscroll(0);
    if (this.linkActivationPointerId === event.pointerId) {
      event.preventDefault();
      event.stopPropagation();
      const link = this.linkActivationLink;
      const validation = this.linkActivationValidation;
      this.linkActivationPointerId = null;
      this.linkActivationLink = null;
      this.linkActivationValidation = undefined;
      this.linkActivationOrigin = null;
      if (this.canvas.hasPointerCapture(event.pointerId)) {
        this.canvas.releasePointerCapture(event.pointerId);
      }
      if (event.type !== "pointercancel") {
        if (link && isSameTerminalLink(link, this.linkAt(event.clientX, event.clientY, true))) {
          this.activateLink(link, event, validation);
        }
      }
      return;
    }
    if (this.mouseReportingPointerId === event.pointerId) {
      event.preventDefault();
      event.stopPropagation();
      this.sendMouse("release", this.mouseReportingButton, event);
      this.mouseReportingPointerId = null;
      this.mouseReportingButton = null;
      if (this.canvas.hasPointerCapture(event.pointerId)) {
        this.canvas.releasePointerCapture(event.pointerId);
      }
      if (event.type === "pointercancel") {
        this.clearHoveredLink();
      } else {
        this.hoverPointer = { x: event.clientX, y: event.clientY };
        this.refreshHoveredLink();
      }
      return;
    }
    if (this.canvas.hasPointerCapture(event.pointerId)) {
      this.canvas.releasePointerCapture(event.pointerId);
    }
    if (event.button === 1 && isMiddleClickPastePlatform()) {
      event.preventDefault();
      return;
    }
    if (!isTerminalPrimaryPress(event)) return;
    if (!this.selectionMoved && this.selectionMode === "cell") {
      this.clearSelection();
    }
    this.options.onSelectionChange();
  };

  private readonly onWheel = (event: WheelEvent) => {
    if (event.deltaY === 0) return;
    event.preventDefault();
    const delta = terminalWheelDeltaRows(
      event,
      this.metrics.height,
      this.rows,
      this.wheelRemainder,
    );
    this.wheelRemainder = delta.remainder;
    this.scrollRows(delta.rows, event);
  };

  private scrollRows(rows: number, event: MouseEvent): void {
    if (rows === 0) return;
    const magnitude = Math.abs(rows);
    if (shouldReportTerminalMouse(this.core.isMouseTracking(), event)) {
      const button = rows < 0 ? 4 : 5;
      for (let index = 0; index < magnitude; index += 1) {
        this.sendMouse("press", button, event);
      }
      return;
    }
    if (this.core.isAlternateScreen()) {
      // Alternate screens have no scrollback; send arrow keys like xterm.
      this.sendInput(terminalWheelArrowData(rows, this.core.isApplicationCursorKeys()));
      return;
    }
    this.scrollViewport(rows);
  }

  private readonly onMouseDown = (event: MouseEvent) => {
    if (event.button === 0 || (event.button === 1 && isMiddleClickPastePlatform())) {
      event.preventDefault();
    }
    this.focus();
  };

  // Chromium middle mouseup pastes PRIMARY into the focused textarea; prevent a second paste.
  private readonly onMouseUp = (event: MouseEvent) => {
    if (event.button === 1 && isMiddleClickPastePlatform()) event.preventDefault();
  };

  private readonly onContextMenu = (event: MouseEvent) => {
    if (shouldReportTerminalMouse(this.core.isMouseTracking(), event)) {
      event.preventDefault();
      return;
    }
    this.options.onContextMenu?.(event);
  };

  private readonly onScrollbarPointerDown = (event: PointerEvent) => {
    if (event.button !== 0) return;
    const state = this.readScrollbarState();
    if (state === null) return;
    const bounds = this.scrollbar.getBoundingClientRect();
    const geometry = terminalScrollbarGeometry(state, bounds.height);
    if (geometry === null) return;
    event.preventDefault();
    event.stopPropagation();
    this.scrollbarPointerId = event.pointerId;
    this.scrollbarPointerOffset =
      event.target === this.scrollbarThumb
        ? event.clientY - bounds.top - geometry.thumbTop
        : geometry.thumbHeight / 2;
    this.scrollbar.setPointerCapture(event.pointerId);
    this.scrollbarToPointer(event.clientY, bounds);
  };

  private readonly onScrollbarPointerMove = (event: PointerEvent) => {
    if (event.pointerId !== this.scrollbarPointerId || this.scrollbarState === null) return;
    event.preventDefault();
    this.scrollbarToPointer(event.clientY, this.scrollbar.getBoundingClientRect());
  };

  private readonly onScrollbarPointerUp = (event: PointerEvent) => {
    if (event.pointerId !== this.scrollbarPointerId) return;
    event.preventDefault();
    this.scrollbarPointerId = null;
    if (this.scrollbar.hasPointerCapture(event.pointerId)) {
      this.scrollbar.releasePointerCapture(event.pointerId);
    }
  };

  private readonly onScrollbarKeyDown = (event: KeyboardEvent) => {
    const state = this.readScrollbarState();
    if (state === null) return;
    let delta = 0;
    switch (event.key) {
      case "ArrowUp":
        delta = -1;
        break;
      case "ArrowDown":
        delta = 1;
        break;
      case "PageUp":
        delta = -Math.max(1, state.len);
        break;
      case "PageDown":
        delta = Math.max(1, state.len);
        break;
      case "Home":
        delta = -state.offset;
        break;
      case "End":
        delta = state.total - state.len - state.offset;
        break;
      default:
        return;
    }
    event.preventDefault();
    event.stopPropagation();
    this.scrollViewport(delta);
  };

  private installEvents(): void {
    this.input.addEventListener("keydown", this.onKeyDown);
    this.input.addEventListener("keyup", this.onKeyUp);
    // App shortcuts stop propagation at window, so observe the same capture target.
    window.addEventListener("keyup", this.onWindowKeyUp, { capture: true });
    window.addEventListener("keydown", this.onWindowKeyDown, { capture: true });
    this.input.addEventListener("focus", this.onFocus);
    this.input.addEventListener("blur", this.onBlur);
    this.input.addEventListener("input", this.onInput);
    this.input.addEventListener("paste", this.onPaste);
    this.input.addEventListener("copy", this.onCopyEvent);
    this.input.addEventListener("compositionstart", this.onCompositionStart);
    this.input.addEventListener("compositionupdate", this.onCompositionUpdate);
    this.input.addEventListener("compositionend", this.onCompositionEnd);
    this.canvas.addEventListener("pointerdown", this.onPointerDown);
    this.canvas.addEventListener("pointermove", this.onPointerMove);
    this.canvas.addEventListener("pointerleave", this.onPointerLeave);
    this.canvas.addEventListener("pointerup", this.onPointerUp);
    this.canvas.addEventListener("pointercancel", this.onPointerUp);
    this.canvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.canvas.addEventListener("mousedown", this.onMouseDown);
    this.canvas.addEventListener("mouseup", this.onMouseUp);
    this.canvas.addEventListener("contextmenu", this.onContextMenu);
    this.scrollbar.addEventListener("pointerdown", this.onScrollbarPointerDown);
    this.scrollbar.addEventListener("pointermove", this.onScrollbarPointerMove);
    this.scrollbar.addEventListener("pointerup", this.onScrollbarPointerUp);
    this.scrollbar.addEventListener("pointercancel", this.onScrollbarPointerUp);
    this.scrollbar.addEventListener("keydown", this.onScrollbarKeyDown);
    window.addEventListener("pointerup", this.onWindowPointerRelease);
    window.addEventListener("pointercancel", this.onWindowPointerRelease);
  }

  private removeEvents(): void {
    this.input.removeEventListener("keydown", this.onKeyDown);
    this.input.removeEventListener("keyup", this.onKeyUp);
    window.removeEventListener("keyup", this.onWindowKeyUp, { capture: true });
    window.removeEventListener("keydown", this.onWindowKeyDown, { capture: true });
    this.input.removeEventListener("focus", this.onFocus);
    this.input.removeEventListener("blur", this.onBlur);
    this.input.removeEventListener("input", this.onInput);
    this.input.removeEventListener("paste", this.onPaste);
    this.input.removeEventListener("copy", this.onCopyEvent);
    this.input.removeEventListener("compositionstart", this.onCompositionStart);
    this.input.removeEventListener("compositionupdate", this.onCompositionUpdate);
    this.input.removeEventListener("compositionend", this.onCompositionEnd);
    this.canvas.removeEventListener("pointerdown", this.onPointerDown);
    this.canvas.removeEventListener("pointermove", this.onPointerMove);
    this.canvas.removeEventListener("pointerleave", this.onPointerLeave);
    this.canvas.removeEventListener("pointerup", this.onPointerUp);
    this.canvas.removeEventListener("pointercancel", this.onPointerUp);
    this.canvas.removeEventListener("wheel", this.onWheel);
    this.canvas.removeEventListener("mousedown", this.onMouseDown);
    this.canvas.removeEventListener("mouseup", this.onMouseUp);
    this.canvas.removeEventListener("contextmenu", this.onContextMenu);
    this.scrollbar.removeEventListener("pointerdown", this.onScrollbarPointerDown);
    this.scrollbar.removeEventListener("pointermove", this.onScrollbarPointerMove);
    this.scrollbar.removeEventListener("pointerup", this.onScrollbarPointerUp);
    this.scrollbar.removeEventListener("pointercancel", this.onScrollbarPointerUp);
    this.scrollbar.removeEventListener("keydown", this.onScrollbarKeyDown);
    window.removeEventListener("pointerup", this.onWindowPointerRelease);
    window.removeEventListener("pointercancel", this.onWindowPointerRelease);
  }

  private scrollViewport(deltaRows: number): void {
    let delta = Math.trunc(deltaRows);
    const state = this.readScrollbarState();
    if (state !== null) {
      const maxOffset = Math.max(0, state.total - state.len);
      const offset = Math.max(0, Math.min(state.offset + delta, maxOffset));
      delta = offset - state.offset;
      this.scrollbarState = { ...state, offset };
    }
    if (delta === 0) return;
    this.core.scroll(delta);
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    this.requestRender();
  }

  private scrollbarToPointer(clientY: number, bounds: DOMRect): void {
    const state = this.scrollbarState;
    if (state === null) return;
    const offset = terminalScrollbarOffsetAtPointer(
      state,
      bounds.height,
      clientY - bounds.top,
      this.scrollbarPointerOffset,
    );
    this.scrollViewport(offset - state.offset);
  }

  private updateScrollbar(): void {
    const state = this.readScrollbarState();
    const geometry =
      state === null
        ? null
        : terminalScrollbarGeometry(
            state,
            Math.max(0, this.mount.clientHeight - CONTENT_PADDING * 2),
          );
    this.scrollbar.hidden = geometry === null;
    if (state === null || geometry === null) return;
    this.scrollbar.setAttribute("aria-valuemin", "0");
    this.scrollbar.setAttribute("aria-valuemax", String(geometry.maxOffset));
    this.scrollbar.setAttribute(
      "aria-valuenow",
      String(Math.max(0, Math.min(state.offset, geometry.maxOffset))),
    );
    this.scrollbarThumb.style.height = `${geometry.thumbHeight}px`;
    this.scrollbarThumb.style.transform = `translateY(${geometry.thumbTop}px)`;
  }

  private readScrollbarState(): GhosttyScrollbar | null {
    const state = this.core.scrollbarState();
    this.scrollbarState = state;
    return state;
  }

  private requestRender(): void {
    if (this.disposed || !this.visible || !this.hasSize) return;
    if (this.deferSynchronizedRender() || this.frame !== 0) return;
    this.frame = window.requestAnimationFrame(() => {
      this.frame = 0;
      this.renderFrame();
    });
  }

  private cancelRender(): void {
    this.cancelSynchronizedRenderTimer();
    if (this.frame !== 0) {
      window.cancelAnimationFrame(this.frame);
      this.frame = 0;
    }
    if (this.cursorTimer !== null) {
      window.clearTimeout(this.cursorTimer);
      this.cursorTimer = null;
    }
  }

  private cancelSynchronizedRenderTimer(): void {
    if (this.synchronizedRenderTimer === null) return;
    window.clearTimeout(this.synchronizedRenderTimer);
    this.synchronizedRenderTimer = null;
  }

  private deferSynchronizedRender(): boolean {
    if (!this.core.isSynchronizedOutput()) {
      this.cancelSynchronizedRenderTimer();
      return false;
    }
    // A frame queued before the opening marker would now consume partial rows.
    if (this.frame !== 0) {
      window.cancelAnimationFrame(this.frame);
      this.frame = 0;
    }
    if (this.cursorTimer !== null) {
      window.clearTimeout(this.cursorTimer);
      this.cursorTimer = null;
    }
    if (this.synchronizedRenderTimer === null) {
      this.synchronizedRenderTimer = window.setTimeout(() => {
        this.synchronizedRenderTimer = null;
        this.core.endSynchronizedOutput();
        this.renderFrame();
      }, SYNCHRONIZED_OUTPUT_RENDER_TIMEOUT_MS);
    }
    return true;
  }

  private renderFrame(): void {
    if (this.disposed || !this.visible) return;
    if (this.frame !== 0) {
      window.cancelAnimationFrame(this.frame);
      this.frame = 0;
    }
    if (this.mount.clientWidth === 0 || this.mount.clientHeight === 0) {
      this.hasSize = false;
      this.forceFullRender = true;
      this.cancelRender();
      return;
    }
    if (this.deferSynchronizedRender()) return;
    const canvasConfiguration = this.pendingCanvasConfiguration;
    if (canvasConfiguration !== null) {
      this.pendingCanvasConfiguration = null;
      this.canvas.width = canvasConfiguration.width;
      this.canvas.height = canvasConfiguration.height;
      this.context.setTransform(canvasConfiguration.ratio, 0, 0, canvasConfiguration.ratio, 0, 0);
      this.canvasConfigured = true;
      this.canvasDevicePixelRatio = canvasConfiguration.ratio;
    }
    this.snapshot = this.core.snapshot();
    if (!this.blinkEnabled()) this.cursorOn = true;
    // Move the origin only on full repaint; dirty-row updates cannot mix origins.
    const scrollState = this.readScrollbarState();
    const anchorBottom = scrollState !== null && scrollState.total > scrollState.len;
    const nextOriginY = terminalContentOriginY(
      this.mountHeight,
      CONTENT_PADDING,
      this.rows,
      this.metrics.height,
      anchorBottom,
    );
    const geometryChanged = canvasConfiguration !== null || nextOriginY !== this.originY;
    if (nextOriginY !== this.originY) {
      this.originY = nextOriginY;
      this.forceFullRender = true;
    }
    this.updateLinkRowStability(geometryChanged);
    this.refreshHoveredLink();
    renderGhosttySnapshot({
      context: this.context,
      snapshot: this.snapshot,
      metrics: this.metrics,
      fontSize: this.fontSize,
      fontFamily: this.fontFamily,
      padding: CONTENT_PADDING,
      originY: this.originY,
      forceFull: this.forceFullRender,
      transparentBackground: this.options.transparentBackground === true,
      cursorOn: this.cursorOn,
      previousCursorY: this.renderedCursorY,
      focused: this.focused && !this.inputBlocked,
      hoveredLinkRange: this.hoveredLink?.range ?? null,
      ...(this.theme.selectionBackground !== undefined
        ? { selectionBackground: this.theme.selectionBackground }
        : {}),
    });
    this.positionInput();
    this.renderedCursorY =
      this.cursorOn && this.snapshot.cursorVisible && this.snapshot.cursorY >= 0
        ? this.snapshot.cursorY
        : null;
    if (this.scrollbarDirty) {
      this.scrollbarDirty = false;
      this.updateScrollbar();
    }
    this.forceFullRender = false;
    this.scheduleCursorBlink();
  }

  private scheduleCursorBlink(): void {
    if (this.cursorTimer !== null) window.clearTimeout(this.cursorTimer);
    this.cursorTimer = null;
    if (!this.blinkEnabled()) return;
    this.cursorTimer = window.setTimeout(() => {
      this.cursorTimer = null;
      this.cursorOn = !this.cursorOn;
      this.requestRender();
    }, CURSOR_BLINK_INTERVAL_MS);
  }

  private blinkEnabled(): boolean {
    const snapshot = this.snapshot;
    if (!snapshot || !this.visible || !this.hasSize) return false;
    return shouldBlinkTerminalCursor({
      focused: this.focused && !this.inputBlocked,
      cursorBlinking: snapshot.cursorBlinking,
      cursorVisible: snapshot.cursorVisible,
      reducedMotion: this.reducedMotionMedia?.matches ?? false,
    });
  }

  private positionInput(): void {
    const snapshot = this.snapshot;
    if (!snapshot || !snapshot.cursorVisible || snapshot.cursorX < 0 || snapshot.cursorY < 0) {
      return;
    }
    const left = CONTENT_PADDING + snapshot.cursorX * this.metrics.width;
    const top = this.originY + snapshot.cursorY * this.metrics.height;
    if (left === this.inputLeft && top === this.inputTop) return;
    this.inputLeft = left;
    this.inputTop = top;
    this.input.style.left = `${left}px`;
    this.input.style.top = `${top}px`;
    this.input.style.height = `${this.metrics.height}px`;
    // A composition follows the cursor while output moves it.
    this.stylePreedit();
    this.stylePrediction();
  }

  private cellAt(clientX: number, clientY: number): { x: number; y: number } {
    const bounds = this.canvas.getBoundingClientRect();
    return {
      x: Math.max(
        0,
        Math.min(
          this.cols - 1,
          Math.floor((clientX - bounds.left - CONTENT_PADDING) / this.metrics.width),
        ),
      ),
      y: Math.max(
        0,
        Math.min(
          this.rows - 1,
          Math.floor((clientY - bounds.top - this.originY) / this.metrics.height),
        ),
      ),
    };
  }

  private activatableLink(link: TerminalLinkWithRange): TerminalLinkWithRange | null {
    const canActivate = this.options.canActivateLink;
    if (!canActivate || canActivate(link.text)) return link;
    return link.fallback && canActivate(link.fallback.text) ? link.fallback : null;
  }

  private validateLink(text: string): Promise<boolean> | undefined {
    if (this.options.canActivateLink?.(text) !== false) return;
    const validation = this.options.validateLink?.(text);
    // A drag can abandon the press before activateLink subscribes to its result.
    void validation?.catch(() => {});
    return validation;
  }

  private activateLink(
    link: TerminalLinkWithRange,
    event: MouseEvent,
    validation = this.validateLink(link.text),
  ): void {
    if (!validation) {
      this.options.onLinkActivate(link.text, event);
      return;
    }
    const requestId = this.linkActivationRequestId;
    const settle = (candidate: TerminalLinkWithRange, pending: Promise<boolean>) =>
      void pending.then(
        (valid) => {
          if (
            this.disposed ||
            !this.visible ||
            requestId !== this.linkActivationRequestId ||
            !isSameTerminalLink(link, this.findLinkAt(event.clientX, event.clientY))
          )
            return;
          if (valid) return this.options.onLinkActivate(candidate.text, event);
          const fallback = candidate.fallback;
          const fallbackValidation = fallback && this.options.validateLink?.(fallback.text);
          if (fallback && fallbackValidation) settle(fallback, fallbackValidation);
          else this.clearSelection();
        },
        () => {},
      );
    settle(link, validation);
  }

  private linkAt(
    clientX: number,
    clientY: number,
    allowValidation = false,
  ): TerminalLinkWithRange | null {
    const link = this.findLinkAt(clientX, clientY);
    if (!link) return null;
    return allowValidation && this.options.validateLink ? link : this.activatableLink(link);
  }

  private findLinkAt(clientX: number, clientY: number): TerminalLinkWithRange | null {
    if (!this.snapshot) return null;
    const cell = terminalGridCellAt({
      bounds: this.canvas.getBoundingClientRect(),
      clientX,
      clientY,
      cols: this.cols,
      rows: this.rows,
      metrics: this.metrics,
      padding: CONTENT_PADDING,
      originY: this.originY,
    });
    if (!cell) return null;
    const explicitHyperlink = this.core.hyperlinkAt(cell.x, cell.y);
    if (explicitHyperlink) {
      const start = { ...cell };
      const end = { ...cell };
      while (true) {
        const previous =
          start.x > 0
            ? { x: start.x - 1, y: start.y }
            : start.y > 0 && this.snapshot.rowData[start.y]?.isWrapContinuation
              ? { x: this.cols - 1, y: start.y - 1 }
              : null;
        if (!previous || this.core.hyperlinkAt(previous.x, previous.y) !== explicitHyperlink) break;
        start.x = previous.x;
        start.y = previous.y;
      }
      while (true) {
        const next =
          end.x + 1 < this.cols
            ? { x: end.x + 1, y: end.y }
            : end.y + 1 < this.rows && this.snapshot.rowData[end.y]?.wrapsToNext
              ? { x: 0, y: end.y + 1 }
              : null;
        if (!next || this.core.hyperlinkAt(next.x, next.y) !== explicitHyperlink) break;
        end.x = next.x;
        end.y = next.y;
      }
      return {
        text: explicitHyperlink,
        range: { start, end },
      };
    }
    return terminalLinkAtPositionWithRange(this.snapshot.rowData, cell.y, cell.x);
  }

  private sendMouse(action: TerminalMouseAction, button: number | null, event: MouseEvent): void {
    const bounds = this.canvas.getBoundingClientRect();
    const data = this.core.encodeMouse({
      action,
      button,
      mods:
        (event.shiftKey ? 1 : 0) |
        (event.ctrlKey ? 1 << 1 : 0) |
        (event.altKey ? 1 << 2 : 0) |
        (event.metaKey ? 1 << 3 : 0),
      x: Math.max(0, event.clientX - bounds.left),
      y: Math.max(0, event.clientY - bounds.top),
      screenWidth: bounds.width,
      screenHeight: bounds.height,
      cellWidth: this.metrics.width,
      cellHeight: this.metrics.height,
      paddingLeft: CONTENT_PADDING,
      paddingRight: CONTENT_PADDING,
      paddingTop: this.originY,
      paddingBottom: Math.max(0, bounds.height - this.originY - this.rows * this.metrics.height),
      anyButtonPressed: event.buttons !== 0,
    });
    const resolution = resolveTerminalMouseData(action, data, this.lastMouseMotionData);
    this.lastMouseMotionData = resolution.nextMotionData;
    if (resolution.send) this.sendInput(data);
  }

  private synchronizeMouseTrackingState(): boolean {
    // Output can toggle DEC 1003; track the prior mode so same-cell motion can start a new session.
    const tracking = this.core.isMouseAnyEventTracking();
    const state = resolveTerminalMouseTrackingState(
      this.mouseAnyEventTracking,
      tracking,
      this.lastMouseMotionData,
    );
    this.mouseAnyEventTracking = state.tracking;
    this.lastMouseMotionData = state.motionData;
    return tracking;
  }

  private buttonFromButtons(buttons: number): number | null {
    if ((buttons & 1) !== 0) return 1;
    if ((buttons & 4) !== 0) return 3;
    if ((buttons & 2) !== 0) return 2;
    if ((buttons & 8) !== 0) return 4;
    if ((buttons & 16) !== 0) return 5;
    return null;
  }
}
