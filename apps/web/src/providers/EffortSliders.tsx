// The two effort controls of composer controls v23 (Wave 5E): a horizontal pill slider in the compact effort popover and a
// full-height vertical fader beside the model picker's list. One component draws both, in GOAT 2's Recessed Precision
// tones: a recessed bevel well (--surface-bevel-outer with an inner rim), a translucent ink fill with a crisp meniscus
// edge, quiet stop ticks and a porcelain/obsidian knob on the horizontal track. It is one role="slider": a click jumps
// to the nearest stop, a drag previews and commits once on release (one change_thread per gesture), and the arrow keys,
// Page Up/Down, Home and End commit each step. Styles live in composerControls.css (pure CSS hover, no box-shadow
// transitions).
import { useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent, type Ref } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { translateTrait } from "./ModelCatalogBadges.tsx";
import { ULTRACODE_STEP, type EffortStep } from "./effortModel.ts";
import "./composerControls.css";

/** The nearest stop for a pointer at ratio 0..1 along the usable track. */
export function stopAtRatio(ratio: number, count: number): number {
  if (count < 2) return 0;
  return Math.round(Math.min(1, Math.max(0, ratio)) * (count - 1));
}

/** The step a key moves to from index, or null when the key is not a slider key. */
export function stopForKey(key: string, index: number, count: number): number | null {
  const last = Math.max(0, count - 1);
  switch (key) {
    case "ArrowRight": case "ArrowUp": case "PageUp": return Math.min(last, index + 1);
    case "ArrowLeft": case "ArrowDown": case "PageDown": return Math.max(0, index - 1);
    case "Home": return 0;
    case "End": return last;
    default: return null;
  }
}

/** Inset of the first and last stop from the track ends: the knob centre (horizontal) or the centre of the 30px ink
 * capsule inside its 2px bezel (vertical), so the fill always ends on a stop. */
const INSET = { horizontal: 12, vertical: 17 } as const;

export function EffortSlider({ orientation, steps, index, label, disabled = false, dimmed = false, sliderRef, onCommit }: {
  readonly orientation: "horizontal" | "vertical";
  readonly steps: ReadonlyArray<EffortStep>;
  readonly index: number;
  /** Accessible name ("Reasoning effort"). */
  readonly label: string;
  readonly disabled?: boolean;
  /** Persistent is on: the linear track steps back, and moving it leaves Persistent. */
  readonly dimmed?: boolean;
  readonly sliderRef?: Ref<HTMLDivElement> | undefined;
  readonly onCommit: (stepId: string) => void;
}) {
  const t = useWebT();
  const track = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const count = steps.length;
  const empty = count < 2;
  const off = disabled || empty;
  const safe = Math.max(0, Math.min(count - 1, index));
  const shown = preview ?? safe;
  const fraction = count > 1 ? shown / (count - 1) : 0;
  const inset = INSET[orientation];
  const shownStep = empty ? undefined : steps[shown];
  const isUltra =
    !dimmed &&
    !empty &&
    (shownStep?.id === ULTRACODE_STEP || shownStep?.id.toLowerCase() === "ultrabrowse");
  const valueText = empty ? t("modelChip.off") : translateTrait(shownStep?.label ?? "", t);

  const commit = (at: number) => {
    const step = steps[at];
    // A dimmed (Persistent) track commits even its current stop: moving it is how the person leaves Persistent.
    if (step && (at !== safe || dimmed)) onCommit(step.id);
  };
  const ratioOf = (e: PointerEvent<HTMLDivElement>) => {
    const box = track.current?.getBoundingClientRect();
    if (!box) return 0;
    if (orientation === "horizontal") return (e.clientX - box.left - inset) / Math.max(1, box.width - 2 * inset);
    return (box.bottom - inset - e.clientY) / Math.max(1, box.height - 2 * inset);
  };
  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (off || e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.focus({ preventScroll: true });
    e.currentTarget.setPointerCapture?.(e.pointerId);
    setPreview(stopAtRatio(ratioOf(e), count));
  };
  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    if (preview === null) return;
    const next = stopAtRatio(ratioOf(e), count);
    if (next !== preview) setPreview(next);
  };
  const onPointerUp = (e: PointerEvent<HTMLDivElement>) => {
    if (preview === null) return;
    const at = stopAtRatio(ratioOf(e), count);
    setPreview(null);
    commit(at);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(e) || off || e.altKey || e.ctrlKey || e.metaKey) return;
    const next = stopForKey(e.key, safe, count);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    commit(next);
  };

  return (
    <div
      ref={sliderRef}
      role="slider"
      tabIndex={off ? -1 : 0}
      aria-label={label}
      aria-orientation={orientation}
      aria-valuemin={0}
      aria-valuemax={Math.max(0, count - 1)}
      aria-valuenow={empty ? 0 : shown}
      aria-valuetext={valueText}
      aria-disabled={off || undefined}
      data-effort-slider={orientation}
      data-dimmed={dimmed ? "" : undefined}
      data-dragging={preview !== null ? "" : undefined}
      data-empty={empty ? "" : undefined}
      data-ultra={isUltra ? "" : undefined}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => setPreview(null)}
      onLostPointerCapture={() => setPreview(null)}
      onKeyDown={onKeyDown}
      style={{ "--cc-f": String(fraction), "--cc-inset": inset + "px" } as CSSProperties}
    >
      <div ref={track} data-effort-slider-well="">
        {empty ? null : <span data-effort-slider-fill="" aria-hidden="true" />}
        {empty ? null : steps.map((step, i) => (
          <span key={step.id} aria-hidden="true" data-effort-slider-stop={step.id}
            data-reached={i <= shown ? "" : undefined} data-current={i === shown && !dimmed ? "" : undefined}
            style={{ "--cc-s": String(count > 1 ? i / (count - 1) : 0) } as CSSProperties} />
        ))}
        {empty || orientation === "vertical" ? null : <span data-effort-slider-thumb="" aria-hidden="true" />}
      </div>
    </div>
  );
}

