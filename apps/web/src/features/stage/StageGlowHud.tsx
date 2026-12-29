// Use the native cursor spec in a sibling overlay outside the captured picture. Hide it while
// the document is hidden or the person has control. Keep one SVG and at most one chip without filters,
// backdrop filters, shadows, will-change, transforms, translation or animation to avoid a compositor layer.
import { cursorSpec, windowBorderLook, withAlpha } from "@goat2/agent-cursor";
import { useDocumentVisible } from "../../hooks/useDocumentVisible.ts";
import type { StageHudState } from "./stageTypes.ts";

export interface StageRect {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

const FITTED_RADIUS_PX = 8;
const CHIP_INSET_PX = 12;

const clampFraction = (value: number) => Math.min(1, Math.max(0, value));

export function StageGlowHud({
  rect,
  hud,
  active,
  typingLabel,
}: {
  /** The picture's box inside the stage viewport; null until a picture is shown. */
  readonly rect: StageRect | null;
  readonly hud: StageHudState;
  /** The agent drives the surface and nobody holds it. */
  readonly active: boolean;
  readonly typingLabel: string;
}) {
  const visible = useDocumentVisible();
  if (!visible || !active || rect === null || rect.width <= 0 || rect.height <= 0) return null;
  const border = windowBorderLook(hud.phase ?? "resting", hud.needsYou);
  const ripple = cursorSpec.ripple;
  const half = border.widthPx / 2;
  const point =
    hud.point !== null && hud.phase === "acting"
      ? { x: rect.left + clampFraction(hud.point.fx) * rect.width, y: rect.top + clampFraction(hud.point.fy) * rect.height }
      : null;
  const chip = hud.keystroke === null ? null : hud.keystroke.kind === "shortcut" ? hud.keystroke.text : typingLabel;
  const chipHeight = cursorSpec.label.heightPx + 4;
  return (
    <div data-stage-glow-hud="" data-capture-excluded="true" aria-hidden="true" className="pointer-events-none absolute inset-0">
      <svg className="absolute inset-0 size-full overflow-visible" focusable="false">
        <rect
          data-stage-hud-box=""
          x={rect.left + half}
          y={rect.top + half}
          width={Math.max(0, rect.width - border.widthPx)}
          height={Math.max(0, rect.height - border.widthPx)}
          rx={FITTED_RADIUS_PX}
          fill="none"
          stroke={border.color}
          strokeOpacity={border.opacity}
          strokeWidth={border.widthPx}
        />
        {point ? (
          <circle
            data-stage-hud-ring=""
            cx={point.x}
            cy={point.y}
            r={ripple.radiusPx}
            fill={withAlpha(border.color, ripple.fillAlpha)}
            stroke={border.color}
            strokeOpacity={ripple.fromOpacity}
            strokeWidth={ripple.strokeWidthPx}
          />
        ) : null}
      </svg>
      {chip !== null ? (
        <div
          className="absolute flex justify-center"
          style={{ left: rect.left, width: rect.width, top: rect.top + rect.height - CHIP_INSET_PX - chipHeight, height: chipHeight }}
        >
          <span
            data-stage-hud-keystroke=""
            className="rounded-md border border-border bg-popover px-2 font-mono text-popover-foreground text-xs tabular-nums"
            style={{ height: chipHeight, lineHeight: `${chipHeight - 2}px` }}
          >
            {chip}
          </span>
        </div>
      ) : null}
    </div>
  );
}
