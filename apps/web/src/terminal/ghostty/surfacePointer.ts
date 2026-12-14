import { terminalGridCellAt } from "./terminalGridCellAt";
import {
  isSameTerminalLink,
  terminalLinkAtPositionWithRange,
  type TerminalLinkWithRange,
} from "./surfaceLinks";
import { isMacPlatform } from "../../lib/utils";
import { SurfaceInput } from "./surfaceInput";
import type { GhosttyScrollbar, GhosttySnapshot } from "./core";
import {
  advanceTerminalSelectionClickSequence,
  ghosttyMouseButton,
  isMiddleClickPastePlatform,
  isTerminalPrimaryPress,
  resolveTerminalMouseData,
  resolveTerminalMouseTrackingState,
  shouldReportTerminalMouse,
  terminalSelectionAutoscrollRows,
  terminalWheelArrowData,
  terminalWheelDeltaRows,
  TERMINAL_LINK_DRAG_THRESHOLD_PX,
  type TerminalMouseAction,
  type TerminalSelectionClickSequence,
} from "./surfaceMouse";

export const CONTENT_PADDING = 4;
const MIN_SCROLLBAR_THUMB_HEIGHT = 18;
const TERMINAL_LINK_HOVER_DELAY_MS = 250;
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

export interface GhosttySelectionPosition {
  readonly start: { readonly x: number; readonly y: number };
  readonly end: { readonly x: number; readonly y: number };
}

/** Pointer capture, link validation, selection, scrolling and mouse reporting. */
export abstract class SurfacePointer extends SurfaceInput {
  abstract readonly canvas: HTMLCanvasElement;
  abstract readonly scrollbar: HTMLDivElement;
  protected abstract readonly scrollbarThumb: HTMLDivElement;
  protected abstract readonly mount: HTMLElement;
  protected abstract readonly onWindowPointerRelease: () => void;
  /** The drawn grid: the shared PTY grid, clamped per axis to the measured one. */
  cols = 1;
  rows = 1;
  protected snapshot: GhosttySnapshot | null = null;
  protected scrollbarDirty = true;
  private scrollbarState: GhosttyScrollbar | null = null;
  private scrollbarPointerId: number | null = null;
  private scrollbarPointerOffset = 0;
  protected originY = CONTENT_PADDING;
  private selectionEnd: { x: number; y: number } | null = null;
  private selectionAnchorScreen: { x: number; y: number } | null = null;
  private selectionMode: "cell" | "word" | "line" = "cell";
  private selectionBase: {
    start: { x: number; y: number };
    end: { x: number; y: number };
  } | null = null;
  protected selectionScrollTimer: number | null = null;
  private selectionScrollDelta = 0;
  private selectionPointer: { x: number; y: number } | null = null;
  private mouseReportingPointerId: number | null = null;
  private mouseReportingButton: number | null = null;
  private linkActivationPointerId: number | null = null;
  private linkActivationLink: TerminalLinkWithRange | null = null;
  private linkActivationValidation: Promise<boolean> | undefined;
  protected linkActivationRequestId = 0;
  private linkActivationOrigin: {
    x: number;
    y: number;
    clickCount: number;
  } | null = null;
  protected hoveredLink: TerminalLinkWithRange | null = null;
  private hoverPointer: { x: number; y: number } | null = null;
  private linkHoverCandidate: TerminalLinkWithRange | null = null;
  private linkHoverTimer: number | null = null;
  protected linkRowStability: Array<{
    row: GhosttySnapshot["rowData"][number];
    changedAt: number;
  }> = [];
  private selectionClickSequence: TerminalSelectionClickSequence | null = null;
  private selectionMoved = false;
  private wheelRemainder = 0;
  private touchScroll: {
    pointerId: number;
    startX: number;
    startY: number;
    lastY: number;
    remainder: number;
    moved: boolean;
  } | null = null;
  protected lastMouseMotionData = "";
  protected mouseAnyEventTracking = false;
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

  protected setSelectionAutoscroll(delta: number): void {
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

  protected clearHoveredLink(cursor = ""): void {
    this.hoverPointer = null;
    this.updateLinkHover(null);
    this.setHoveredLink(null);
    this.canvas.style.cursor = cursor;
  }

  protected refreshHoveredLink(): void {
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

  protected updateLinkRowStability(reset: boolean): void {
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

  protected installEvents(): void {
    this.installInputEvents();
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

  protected removeEvents(): void {
    this.removeInputEvents();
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

  protected scrollViewport(deltaRows: number): void {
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

  protected updateScrollbar(): void {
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

  protected readScrollbarState(): GhosttyScrollbar | null {
    const state = this.core.scrollbarState();
    this.scrollbarState = state;
    return state;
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

  protected synchronizeMouseTrackingState(): boolean {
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
