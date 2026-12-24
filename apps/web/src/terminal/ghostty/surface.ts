import type { TerminalRenderer } from "./webglRenderer";
import type { CursorOverlay, Paint } from "./cursorOverlay";
import type { OutputPacer } from "./outputPacer";
import type { ResizeVeil } from "./resizeVeil";
export { isTerminalCopyShortcut } from "./surfaceShortcuts";
import { shouldBlinkTerminalCursor, terminalContentOriginY } from "./surfaceGeometry";
export { terminalContentOriginY } from "./surfaceGeometry";
import { createOsc52Scanner, type Osc52Scanner } from "../osc52";
import {
  ensureTerminalSymbolsFont,
  terminalFontFamily,
  loadTerminalFontFamily,
  terminalFontSize,
} from "./surfaceFont";
import type { GhosttySnapshot, GhosttyTerminalCore, GhosttyTheme } from "./core";
import type { ImageLayer } from "./imageLayer";
import type { GhosttyCellMetrics } from "./renderer";
import { observeResize } from "../../lib/observeResize";
import { t } from "gt-react";
import { DEFAULT_LOCALE } from "../../i18n/locales";
import { getI18nSnapshot, subscribeI18n } from "../../i18n/runtime";
import type { PasteHazardReport, TerminalPredictiveEcho } from "@goat2/client";
import { recordTransportTrace } from "../../host/transportTrace.ts";

import { SurfacePointer, CONTENT_PADDING } from "./surfacePointer";
export type { TerminalScrollbarGeometry, GhosttySelectionPosition } from "./surfacePointer";
export {
  advanceTerminalSelectionClickSequence,
  resolveTerminalMouseData,
  terminalSelectionAutoscrollRows,
  terminalWheelDeltaRows,
  type TerminalSelectionClickSequence,
} from "./surfaceMouse";
export {
  applyTerminalCopyEvent,
  clearPrimedTerminalCopyInput,
  isTerminalCompositionKey,
  primeTerminalCopyInput,
} from "./surfaceInput";

const NEAR_RTT_MS = 50;
const SYNCHRONIZED_OUTPUT_MIN_TIMEOUT_MS = 1_000;
const SYNCHRONIZED_OUTPUT_MAX_TIMEOUT_MS = 20_000;

/**
 * How long a synchronized update (DEC mode 2026) may stay open before the frame is drawn anyway. A distant host needs
 * several round trips to send one whole frame; a near one recovers from a program that never ends its update.
 */
export function resolveSynchronizedOutputTimeoutMs(srttMs: number | null): number {
  if (srttMs === null || srttMs <= NEAR_RTT_MS) return SYNCHRONIZED_OUTPUT_MIN_TIMEOUT_MS;
  return Math.min(
    SYNCHRONIZED_OUTPUT_MAX_TIMEOUT_MS,
    Math.round(SYNCHRONIZED_OUTPUT_MIN_TIMEOUT_MS + 8 * srttMs),
  );
}

export interface GhosttyTerminalFont {
  readonly family?: string;
  readonly size?: number;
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
  /**
   * Viewer-scoped OSC 52 clipboard write handler; defaults to `navigator.clipboard?.writeText`.
   * Invoked ONLY when this surface is the active, focused, visible terminal viewer and NOT replaying.
   */
  readonly onClipboardWrite?: (text: string) => void | Promise<void>;
  /** The smoothed round trip to the host (ms), null while unknown. */
  readonly getTransportRttMs?: () => number | null;
  /** Asked before a hazardous paste is sent; without it every paste goes through. */
  readonly confirmPaste?: (report: PasteHazardReport) => Promise<PasteChoice>;
}

/** What the person decided about a hazardous paste. */
export type PasteChoice = "cancel" | "sanitize" | "paste";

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

export class GhosttyTerminalSurface extends SurfacePointer {
  private readonly stopObservingI18n: () => void;
  readonly canvas: HTMLCanvasElement;
  readonly input: HTMLTextAreaElement;
  readonly scrollbar: HTMLDivElement;
  /**
   * The text of the in-progress IME composition. The grid draws it in the cursor's row, and this element stays hidden. It
   * shows the text over the cursor cell only while the grid cannot.
   */
  readonly preedit: HTMLDivElement;
  /** Typed characters drawn ahead of a slow echo (options.predictiveEcho); null when the option is off. */
  readonly prediction: HTMLDivElement | null;

  protected readonly mount: HTMLElement;
  private measuredCols = 1;
  private measuredRows = 1;
  private sharedGrid: { readonly cols: number; readonly rows: number } | null = null;
  private readonly context: CanvasRenderingContext2D;
  protected readonly core: GhosttyTerminalCore;
  protected readonly options: GhosttyTerminalSurfaceOptions;
  protected visible: boolean;
  private hasSize = false;
  protected metrics: GhosttyCellMetrics;
  protected fontFamily: string;
  private requestedFontFamily: string | undefined;
  protected fontSize: number;
  private fontEpoch = 0;
  private pendingFontEpoch: number | null = null;
  private metricsChanged = false;
  private readonly stopObservingResize: () => void;
  protected readonly scrollbarThumb: HTMLDivElement;
  protected readonly presentation: typeof import("./presentation");
  private readonly renderer: TerminalRenderer;
  private readonly pacer: OutputPacer;
  private readonly cursor: CursorOverlay;
  private readonly images: ImageLayer;
  private readonly veil: ResizeVeil;
  /** The row the last paint drew a composition in. */
  private preeditRow: number | null = null;
  private frame = 0;
  private synchronizedTail = 0;
  private synchronizedRenderTimer: number | null = null;
  private resizeNotifyTimer: number | null = null;
  private mountHeight = 0;
  private readonly outputListeners = new Set<() => void>();
  private resizeNotified = false;
  private canvasConfigured = false;
  private canvasDevicePixelRatio = 0;
  private metricsDevicePixelRatio: number;
  private pendingCanvasConfiguration: {
    readonly width: number;
    readonly height: number;
    readonly ratio: number;
  } | null = null;
  protected theme: GhosttyTheme;
  private dprMedia: MediaQueryList | null = null;
  private readonly reducedMotionMedia = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  private inputLeft = -1;
  private inputTop = -1;
  protected readonly predictor: TerminalPredictiveEcho | null;
  private predictorDecoder: TextDecoder | null = null;
  private readonly osc52: Osc52Scanner = createOsc52Scanner();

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
    metricsDevicePixelRatio: number,
    fontFamily: string,
    options: GhosttyTerminalSurfaceOptions,
    stopObservingI18n: () => void,
    presentation: typeof import("./presentation"),
  ) {
    super();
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
    this.metricsDevicePixelRatio = metricsDevicePixelRatio;
    this.options = options;
    this.visible = options.visible ?? true;
    this.theme = options.theme;
    this.fontFamily = fontFamily;
    this.requestedFontFamily = options.font?.family;
    this.fontSize = terminalFontSize(options.font?.size);
    this.presentation = presentation;
    const echo = options.predictiveEcho === true ? presentation.createPredictiveEcho(mount) : null;
    this.predictor = echo?.predictor ?? null;
    this.prediction = echo?.prediction ?? null;
    this.predictorDecoder = this.predictor ? new TextDecoder("utf-8", { ignoreBOM: true }) : null;
    const { TerminalRenderer, OutputPacer, CursorOverlay, ImageLayer, ResizeVeil } = presentation;
    this.renderer = new TerminalRenderer(
      mount,
      () => {
        this.forceFullRender = true;
        this.requestRender();
      },
      () => this.visible && this.hasSize && !document.hidden && !this.disposed,
    );
    this.pacer = new OutputPacer(!this.visible || document.hidden, (data, deferred, returning) =>
      this.applyOutput(data, deferred, returning),
    );
    this.images = new ImageLayer(mount, input);
    this.cursor = new CursorOverlay(mount);
    this.veil = new ResizeVeil(mount);
    document.addEventListener("visibilitychange", this.onVisibilityChange);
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
    // A pinned bitmap must not contribute its old intrinsic size to a flex
    // parent during a drag. The mount owns layout and clips any overflow.
    canvas.style.position = "absolute";
    canvas.style.inset = "0 auto auto 0";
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
    if (options.visible !== false && !document.hidden)
      context[paint](0, 0, canvas.width, canvas.height);
    const stopObservingI18n = subscribeI18n(updateAccessibleNames);
    try {
      const fontSize = terminalFontSize(options.font?.size);
      try {
        // Load bundled fonts before measuring; fallback metrics would size the wrong grid.
        await ensureTerminalSymbolsFont();
      } catch {}
      const [fontFamily, presentation] = await Promise.all([
        loadTerminalFontFamily(options.font?.family, fontSize),
        import("./presentation"),
      ]);
      const { measureGhosttyCell, terminalGridSize, GhosttyTerminalCore } = presentation;
      const initialDpr = window.devicePixelRatio || 1;
      const metrics = measureGhosttyCell(context, fontSize, fontFamily, initialDpr);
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
        initialDpr,
        fontFamily,
        options,
        stopObservingI18n,
        presentation,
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
    this.onVisibilityChange();
  }

  private readonly onVisibilityChange = () => {
    const hidden = !this.visible || document.hidden;
    this.pacer.setHidden(hidden);
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    if (hidden) {
      this.veil.clear();
      this.cursor.hide();
      this.linkActivationRequestId += 1;
      this.clearHoveredLink();
      this.linkRowStability = [];
      this.cancelRender();
      this.setSelectionAutoscroll(0);
      return;
    }
    this.fit();
  };

  write(data: string | Uint8Array): void {
    if (this.disposed) return;
    this.pacer.write(data);
    if (this.pacer.pending && this.predictor) this.resetPrediction();
  }

  protected restartCursor(): void {
    this.cursor.restart();
  }

  private isActiveClipboardViewer(): boolean {
    if (this.disposed || !this.focused || !this.visible || document.hidden) return false;
    if (document.activeElement !== this.input) return false;
    return typeof document.hasFocus !== "function" || document.hasFocus();
  }

  private writeOsc52Clipboard(text: string): void {
    if (this.options.onClipboardWrite) {
      void Promise.resolve(this.options.onClipboardWrite(text)).catch(() => {});
      return;
    }
    const clipboard = navigator.clipboard;
    if (typeof clipboard?.writeText === "function") {
      void Promise.resolve(clipboard.writeText(text)).catch(() => {});
    }
  }

  private applyOutput(data: Uint8Array, deferred: boolean, returning: boolean): void {
    // ThreadTerminalDrawer.synchronizeTerminalOutput compares the selection
    // across synchronous writes. Mirror its 3,000-cell bound on deferred ones.
    const cells = deferred ? this.getSelectionCellCount() : 0;
    const selection = cells > 0 && cells <= 3000 ? this.getSelection() : "";
    this.core.write(
      data,
      this.synchronizedRenderTimer === null && this.synchronizedTail === 0
        ? undefined
        : () => this.cancelSynchronizedRenderTimer(),
    );
    const osc52Writes = this.osc52.scan(data);
    const latestOsc52 = osc52Writes.at(-1);
    if (latestOsc52 !== undefined && !returning && this.isActiveClipboardViewer()) {
      // Only write the latest validated clipboard payload in this chunk for the active viewer.
      this.writeOsc52Clipboard(latestOsc52);
    }
    if (this.synchronizedTail > 0) {
      this.synchronizedTail = Math.max(0, this.synchronizedTail - data.byteLength);
      if (!this.synchronizedTail) this.core.endSynchronizedOutput();
    }
    if (cells > 3000 || (cells > 0 && this.getSelection() !== selection)) {
      this.clearSelection({ source: "output" });
    }
    this.restartCursor();
    if (this.predictor && this.predictorDecoder) {
      const text = this.predictorDecoder.decode(data, { stream: true });
      if (text.length > 0) this.predictor.noteOutput(text, Date.now());
      // Full-screen programs draw their own echo anywhere on the screen: never predict there.
      if (this.pacer.pending || this.core.isAlternateScreen()) this.predictor.reset();
      this.renderPrediction();
    }
    this.synchronizeMouseTrackingState();
    this.scrollbarDirty = true;
    this.requestRender();
    for (const listener of this.outputListeners) listener();
  }

  resetAndWrite(data: string | Uint8Array): void {
    if (this.disposed) return;
    this.cancelSynchronizedRenderTimer();
    this.pacer.reset();
    // Replay / reset never writes to the system clipboard and discards any partial OSC 52.
    this.osc52.reset();
    if (this.predictor) this.predictorDecoder = new TextDecoder("utf-8", { ignoreBOM: true });
    this.lastMouseMotionData = "";
    this.core.resetAndWrite(data);
    this.predictor?.reset();
    this.renderPrediction();
    this.synchronizeMouseTrackingState();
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
    const ratio = window.devicePixelRatio || 1;
    this.metrics = this.presentation.measureGhosttyCell(
      this.context,
      this.fontSize,
      this.fontFamily,
      ratio,
    );
    this.metricsDevicePixelRatio = ratio;
    this.metricsChanged = true;
    this.inputLeft = -1;
    this.inputTop = -1;
    this.forceFullRender = true;
    this.scrollbarDirty = true;
    this.fit();
    this.requestRender();
  }

  private readonly onReducedMotionChange = () => {
    if (this.disposed) return;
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
    const ratio = window.devicePixelRatio || 1;
    const metrics = this.presentation.measureGhosttyCell(
      this.context,
      this.fontSize,
      this.fontFamily,
      ratio,
    );
    if (
      ratio === this.metricsDevicePixelRatio &&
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
    return this.presentation.terminalGridSize(width, height, this.metrics, CONTENT_PADDING);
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
    let shouldRender = false;
    // Re-snap cell metrics whenever devicePixelRatio changes (monitor move or zoom), tracked
    // independently of canvasDevicePixelRatio which lags while synchronized output (mode 2026) is open.
    if (this.metricsDevicePixelRatio !== ratio) {
      this.metrics = this.presentation.measureGhosttyCell(
        this.context,
        this.fontSize,
        this.fontFamily,
        ratio,
      );
      this.metricsDevicePixelRatio = ratio;
      this.metricsChanged = true;
      this.inputLeft = -1;
      this.inputTop = -1;
      this.forceFullRender = true;
      this.scrollbarDirty = true;
      shouldRender = true;
    }
    const pixelWidth = Math.max(1, Math.round(width * ratio));
    const pixelHeight = Math.max(1, Math.round(height * ratio));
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
    const grid = this.gridFor(width, height);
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
    this.veil.received(grid);
    if (this.hasSize && this.applyGrid()) this.requestRender();
  }

  private applyGrid(): boolean {
    // libghostty ends synchronized output on resize. Commit the grid with the
    // backing store so a divider drag cannot expose half an update.
    if (this.core.isSynchronizedOutput()) return false;
    const cols = Math.min(this.sharedGrid?.cols ?? this.measuredCols, this.measuredCols);
    const rows = Math.min(this.sharedGrid?.rows ?? this.measuredRows, this.measuredRows);
    if (cols === this.cols && rows === this.rows && !this.metricsChanged) return false;
    this.metricsChanged = false;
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
    this.veil.clear();
    this.resizeNotified = true;
    if (this.resizeNotifyTimer !== null) window.clearTimeout(this.resizeNotifyTimer);
    this.resizeNotifyTimer = window.setTimeout(() => {
      this.resizeNotifyTimer = null;
      if (!this.disposed) this.dispatchResize();
    }, 150);
  }

  private dispatchResize(): void {
    if (this.visible && !document.hidden)
      this.veil.sent(this.measuredCols, this.measuredRows, this.sharedGrid);
    this.options.onResize(this.measuredCols, this.measuredRows);
  }

  // Flush on release so immediate typing reaches a shell with the settled width.
  protected readonly onWindowPointerRelease = () => {
    if (this.disposed || this.resizeNotifyTimer === null) return;
    this.fit();
    if (this.resizeNotifyTimer === null) return;
    window.clearTimeout(this.resizeNotifyTimer);
    this.resizeNotifyTimer = null;
    this.dispatchResize();
  };

  /** MUX-3: runs after each output write is applied (the smart scroll lock reads isAtBottom then). */
  onOutput(listener: () => void): () => void {
    this.outputListeners.add(listener);
    return () => {
      this.outputListeners.delete(listener);
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.pacer.reset();
    this.renderer.dispose();
    this.images.dispose();
    this.cursor.dispose();
    this.veil.dispose();
    document.removeEventListener("visibilitychange", this.onVisibilityChange);
    if (surfacesByMount.get(this.mount) === this) surfacesByMount.delete(this.mount);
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
    this.removeEvents();
    this.core.dispose();
    this.preedit.remove();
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

  protected requestRender(): void {
    if (this.disposed || document.hidden || !this.visible || !this.hasSize || this.pacer.returning)
      return;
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
  }

  private cancelSynchronizedRenderTimer(): void {
    this.synchronizedTail = 0;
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
    if (this.synchronizedRenderTimer === null && !this.synchronizedTail) {
      // The transport ends at this window's host. A terminal on another machine is farther: its echo says how far.
      const rtt = Math.max(
        this.options.getTransportRttMs?.() ?? 0,
        this.predictor?.roundTripMs ?? 0,
      );
      const timeout = resolveSynchronizedOutputTimeoutMs(rtt);
      this.synchronizedRenderTimer = window.setTimeout(() => {
        this.synchronizedRenderTimer = null;
        // A closing marker already received by the deadline belongs to the
        // atomic update. Later traffic must not postpone recovery indefinitely.
        this.synchronizedTail = this.pacer.queuedUnits;
        if (this.synchronizedTail) return;
        recordTransportTrace("synchronized_output_timeout", timeout);
        this.core.endSynchronizedOutput();
        this.renderFrame();
      }, timeout);
    }
    return true;
  }

  private renderFrame(): void {
    if (this.disposed || document.hidden || !this.visible) return;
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
    if (this.pacer.returning || this.deferSynchronizedRender()) return;
    this.applyGrid();
    const canvasConfiguration = this.pendingCanvasConfiguration;
    if (canvasConfiguration !== null) {
      this.pendingCanvasConfiguration = null;
      this.canvas.style.width = canvasConfiguration.width / canvasConfiguration.ratio + "px";
      this.canvas.style.height = canvasConfiguration.height / canvasConfiguration.ratio + "px";
      this.canvas.style.maxWidth = "none";
      this.canvas.width = canvasConfiguration.width;
      this.canvas.height = canvasConfiguration.height;
      this.context.setTransform(canvasConfiguration.ratio, 0, 0, canvasConfiguration.ratio, 0, 0);
      this.canvasConfigured = true;
      this.canvasDevicePixelRatio = canvasConfiguration.ratio;
    }
    this.snapshot = this.core.snapshot();
    // Move the origin only on full repaint; dirty-row updates cannot mix origins.
    const scrollState = this.readScrollbarState();
    const anchorBottom = scrollState !== null && scrollState.total > scrollState.len;
    const nextOriginY = terminalContentOriginY(
      this.mountHeight,
      CONTENT_PADDING,
      this.rows,
      this.metrics.height,
      anchorBottom,
      this.canvasDevicePixelRatio || window.devicePixelRatio || 1,
    );
    const geometryChanged = canvasConfiguration !== null || nextOriginY !== this.originY;
    if (nextOriginY !== this.originY) {
      this.originY = nextOriginY;
      this.forceFullRender = true;
    }
    this.updateLinkRowStability(geometryChanged);
    this.refreshHoveredLink();
    const paint = this.paintOf(this.withPreedit(this.snapshot));
    this.renderer.draw(paint);
    this.images.draw(paint, this.core.images());
    this.cursor.draw(paint, this.blinkEnabled());
    this.positionInput();
    if (this.preedit.textContent) {
      this.stylePreedit();
      this.preedit.hidden = this.preeditRow !== null;
    }
    if (this.scrollbarDirty) {
      this.scrollbarDirty = false;
      this.updateScrollbar();
    }
    this.forceFullRender = false;
  }

  /**
   * Repaints only the composition, from the last frame: a synchronized update may stay open for seconds, and typing must
   * neither wait for it nor show half of it.
   */
  protected paintPreedit(): boolean {
    const { snapshot } = this;
    const ready =
      snapshot &&
      !this.disposed &&
      !document.hidden &&
      this.visible &&
      this.hasSize &&
      this.canvasConfigured &&
      this.pendingCanvasConfiguration === null &&
      !this.metricsChanged;
    if (!ready || (!this.preedit.textContent && this.preeditRow === null)) return false;
    const composed = this.withPreedit({ ...snapshot, dirtyRows: new Set() });
    const paint: Paint = { ...this.paintOf(composed), forceFull: false };
    this.renderer.draw(paint);
    this.images.draw(paint, this.core.images());
    this.cursor.draw(paint, this.blinkEnabled());
    return this.preeditRow !== null;
  }

  private withPreedit(snapshot: GhosttySnapshot): GhosttySnapshot {
    const composed = this.presentation.composePreedit(snapshot, this.preedit.textContent ?? "", (text) =>
      this.core.graphemeWidth(text),
    );
    const before = this.preeditRow;
    this.preeditRow = composed ? snapshot.cursorY : null;
    if (before === null && this.preeditRow === null) return snapshot;
    const dirtyRows = new Set(snapshot.dirtyRows);
    for (const row of [before, this.preeditRow]) if (row !== null) dirtyRows.add(row);
    return { ...(composed ?? snapshot), dirtyRows };
  }

  private paintOf(snapshot: GhosttySnapshot): Paint {
    return {
      context: this.context,
      snapshot,
      metrics: this.metrics,
      fontSize: this.fontSize,
      fontFamily: this.fontFamily,
      padding: CONTENT_PADDING,
      originY: this.originY,
      forceFull: this.forceFullRender,
      transparentBackground: this.options.transparentBackground === true,
      cursorOn: false,
      focused: this.focused && !this.inputBlocked,
      hoveredLinkRange: this.hoveredLink?.range ?? null,
      ...(this.theme.selectionBackground !== undefined
        ? { selectionBackground: this.theme.selectionBackground }
        : {}),
    };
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
}
