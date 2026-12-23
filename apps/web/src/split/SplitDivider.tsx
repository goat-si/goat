// The one divider of every split: the thread multiplexer, the Terminals workspace, the bot home's split thread and its
// docked panel. A 10px band takes the pointer over a 1px line. A drag is drawn at most once per frame through onPreview
// and saved once through onCommit, so a store or the disk never sees the frames between. Escape or a cancelled pointer
// puts the start value back, and a drag never takes focus from the terminal or composer the person is typing in.
import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import "./splitDivider.css";

export interface SplitDividerProps {
  /** How the line runs: "vertical" sits between two columns, "horizontal" between two rows. */
  readonly line: "vertical" | "horizontal";
  readonly label: string;
  readonly controls?: string | undefined;
  readonly value: number;
  readonly min: number;
  readonly max: number;
  readonly valueText?: string | undefined;
  /** -1 when moving right or down makes the value smaller (a panel docked at the right). */
  readonly direction?: 1 | -1;
  /** Pixels one unit of the value covers, read once when a drag starts. Left out, the value is in pixels. */
  readonly unitPx?: ((divider: HTMLElement) => number) | undefined;
  readonly step: number;
  readonly largeStep: number;
  /** Draws a value without saving it. */
  readonly onPreview: (value: number, divider: HTMLElement) => void;
  readonly onCommit: (value: number) => void;
  /** Drops the preview after Escape, a cancelled pointer or a drag that ended where it began. Left out, the start value is drawn again. */
  readonly onCancel?: (() => void) | undefined;
  /** Double-click and Enter. */
  readonly onEqualize: () => void;
  /** Lies over the left edge of a panel instead of taking its own 1px between two cells. */
  readonly edge?: boolean;
  /** The panel already draws the seam, so the line shows only on hover, focus and drag. */
  readonly bare?: boolean;
  readonly hidden?: boolean;
  /** Marks for tests and the shared handle rules. */
  readonly data?: Readonly<Record<`data-${string}`, string>>;
}

interface Drag {
  readonly pointer: number;
  readonly origin: number;
  readonly start: number;
  readonly unit: number;
  readonly divider: HTMLElement;
  readonly stopListening: () => void;
  current: number;
  frame: number | null;
  moved: boolean;
}

/** Pixels per percent of the split the divider sits in. */
export function shareUnitPx(divider: HTMLElement): number {
  const box = divider.parentElement?.getBoundingClientRect();
  return box === undefined ? 0 : (divider.dataset.line === "vertical" ? box.width : box.height) / 100;
}

/** Draws a share straight on the two cells beside the divider, so a drag re-renders neither pane. The committed layout
 * sets the same two values. */
export function previewShare(share: number, divider: HTMLElement): void {
  const before = divider.previousElementSibling;
  const after = divider.nextElementSibling;
  if (before instanceof HTMLElement) before.style.flexGrow = String(share);
  if (after instanceof HTMLElement) after.style.flexGrow = String(100 - share);
}

export function SplitDivider(props: SplitDividerProps) {
  const { line, value, min, max, direction = 1 } = props;
  const vertical = line === "vertical";
  const latest = useLatestRef(props);
  const drag = useRef<Drag | null>(null);
  const [dragging, setDragging] = useState(false);
  const clamp = (next: number) => Math.min(latest.current.max, Math.max(latest.current.min, next));

  const finish = (outcome: "commit" | "cancel") => {
    const live = drag.current;
    if (live === null) return;
    drag.current = null;
    live.stopListening();
    if (live.frame !== null) cancelAnimationFrame(live.frame);
    setDragging(false);
    if (!live.moved) return;
    if (outcome === "commit" && live.current !== live.start) {
      latest.current.onPreview(live.current, live.divider);
      latest.current.onCommit(live.current);
    } else if (latest.current.onCancel) latest.current.onCancel();
    // The value as it is now: the split may have changed during the drag (evened from the keyboard).
    else latest.current.onPreview(latest.current.value, live.divider);
  };

  const track = (live: Drag, event: PointerEvent<HTMLDivElement>) => {
    const delta = (vertical ? event.clientX : event.clientY) - live.origin;
    if (delta === 0 && !live.moved) return;
    live.moved = true;
    live.current = clamp(live.start + (direction * delta) / live.unit);
  };

  // A divider that leaves the page in the middle of a drag (its pane closed, the window narrowed) drops its frame, its
  // Escape listener and the caller's preview.
  const [attach] = useState(() => () => () => {
    const live = drag.current;
    drag.current = null;
    if (live === null) return;
    live.stopListening();
    if (live.frame !== null) cancelAnimationFrame(live.frame);
    if (live.moved) latest.current.onCancel?.();
  });

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || drag.current !== null) return;
    const divider = event.currentTarget;
    const unit = props.unitPx?.(divider) ?? 1;
    if (!(unit > 0)) return;
    const onEscape = (key: globalThis.KeyboardEvent) => {
      if (key.key !== "Escape") return;
      key.preventDefault();
      key.stopImmediatePropagation();
      finish("cancel");
    };
    window.addEventListener("keydown", onEscape, true);
    drag.current = {
      pointer: event.pointerId,
      origin: vertical ? event.clientX : event.clientY,
      start: value,
      unit,
      divider,
      stopListening: () => window.removeEventListener("keydown", onEscape, true),
      current: value,
      frame: null,
      moved: false,
    };
    divider.setPointerCapture?.(event.pointerId);
    setDragging(true);
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const live = drag.current;
    if (live === null || live.pointer !== event.pointerId) return;
    track(live, event);
    if (!live.moved || live.frame !== null) return;
    live.frame = requestAnimationFrame(() => {
      live.frame = null;
      if (drag.current === live) latest.current.onPreview(live.current, live.divider);
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(event) || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      props.onEqualize();
      return;
    }
    const step = event.shiftKey ? props.largeStep : props.step;
    const back = vertical ? "ArrowLeft" : "ArrowUp";
    const forward = vertical ? "ArrowRight" : "ArrowDown";
    const next = event.key === back ? value - direction * step
      : event.key === forward ? value + direction * step
      : event.key === "Home" ? min
      : event.key === "End" ? max
      : null;
    if (next === null) return;
    event.preventDefault();
    event.stopPropagation();
    props.onCommit(clamp(next));
  };

  return (
    <div
      ref={attach}
      className="goat2-split-divider"
      role="separator"
      tabIndex={0}
      aria-orientation={line}
      aria-label={props.label}
      aria-controls={props.controls}
      aria-valuemin={Math.round(min)}
      aria-valuemax={Math.round(max)}
      aria-valuenow={Math.round(value)}
      aria-valuetext={props.valueText}
      data-line={line}
      data-edge={props.edge ? "" : undefined}
      data-bare={props.bare ? "" : undefined}
      data-dragging={dragging ? "true" : undefined}
      style={props.hidden ? { display: "none" } : undefined}
      {...props.data}
      onMouseDown={(event) => event.preventDefault()}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={(event) => {
        const live = drag.current;
        if (live === null || live.pointer !== event.pointerId) return;
        track(live, event);
        finish("commit");
      }}
      onPointerCancel={() => finish("cancel")}
      onLostPointerCapture={() => finish("commit")}
      onDoubleClick={props.onEqualize}
      onKeyDown={onKeyDown}
    >
      <span className="goat2-split-divider-line" aria-hidden="true" />
      <span className="goat2-split-divider-grip" aria-hidden="true" />
    </div>
  );
}
