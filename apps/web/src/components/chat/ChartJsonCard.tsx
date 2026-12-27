import { useWebT } from "../../i18n/index";
// Native Tier-1 SVG renderer for ```chart-json fences (0 iframe, 0 LRU slot, <1ms render).
import {
  CHART_DEFAULT_PALETTE_DARK,
  parseChartJson,
  type NormalizedChartSpec,
} from "@goat2/client/runtime/shared/chartJson";
import { computeChartLayout } from "@goat2/client/runtime/shared/chartLayout";
import type { ChartHitTarget } from "@goat2/client/runtime/shared/chartLayoutModel";
import { CheckIcon, CopyIcon } from "~/components/solar";
import { memo, type ReactNode, useEffect, useRef, useState } from "react";
import { Button } from "~/components/ui/button";
import { observeResize } from "../../lib/observeResize";
import { cn } from "~/lib/utils";

export interface ChartJsonCardProps {
  readonly code: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly fallback?: ReactNode;
}

const DEFAULT_SVG_WIDTH = 560;
const SKELETON_HEIGHT_PX = 240;

function resolveSeriesColor(color: string | undefined, colorIndex: number): string {
  if (color) return color;
  const idx = ((colorIndex % 6) + 6) % 6;
  const fallback = CHART_DEFAULT_PALETTE_DARK[idx] ?? "#60a5fa";
  return `var(--chart-${idx + 1}, ${fallback})`;
}

export const ChartJsonCard = memo(function ChartJsonCard({
  code,
  isFinal,
  title,
  fallback,
}: ChartJsonCardProps) {
  const t = useWebT();
  const containerRef = useRef<HTMLDivElement>(null);
  const [measuredWidth, setMeasuredWidth] = useState(DEFAULT_SVG_WIDTH);
  const [hiddenSeries, setHiddenSeries] = useState<ReadonlySet<number>>(() => new Set());
  const [activeHitId, setActiveHitId] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- Observes container width via shared observeResize for responsive SVG viewBox sizing.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const update = (raw: number) => {
      if (!Number.isFinite(raw) || raw < 120) return;
      const quantized = Math.max(260, Math.min(1200, Math.round(raw / 8) * 8));
      setMeasuredWidth((prev) => (prev === quantized ? prev : quantized));
    };
    update(el.clientWidth);
    return observeResize(el, ([entry]) => {
      if (entry) update(entry.contentRect.width);
    });
  }, []);

  const parsed = parseChartJson(code, { streaming: !isFinal });

  // Hold last valid spec during streaming so mid-token JSON breaks never flicker.
  const [lastValid, setLastValid] = useState<{
    readonly code: string;
    readonly spec: NormalizedChartSpec;
  } | null>(null);
  if (parsed.ok && lastValid?.code !== code) {
    setLastValid({ code, spec: parsed.spec });
  }

  const activeSpec: NormalizedChartSpec | null = parsed.ok
    ? parsed.spec
    : !isFinal
      ? (lastValid?.spec ?? null)
      : null;

  const layout = activeSpec ? computeChartLayout(activeSpec, measuredWidth, { hiddenSeries }) : null;

  // Invalid final JSON silently falls back to standard highlighted code block.
  if (!activeSpec || !layout) {
    if (isFinal) {
      return <>{fallback ?? null}</>;
    }
    return (
      <div
        ref={containerRef}
        data-chart-json="true"
        data-chart-skeleton="true"
        className="my-2 flex w-full items-center justify-center rounded-lg border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--muted)) text-xs text-muted-foreground"
        style={{ contain: "layout style", height: SKELETON_HEIGHT_PX }}
      >
        {title?.trim() ? t("chart.renderingNamed", { title: title.trim() }) : t("chart.renderingDefault")}
      </div>
    );
  }

  const displayTitle = activeSpec.title ?? title?.trim();
  const activeHit: ChartHitTarget | undefined =
    activeHitId !== null ? layout.hitTargets.find((h) => h.id === activeHitId) : undefined;

  const toggleLegendIndex = (index: number) => {
    setHiddenSeries((prev) => {
      const next = new Set(prev);
      if (next.has(index)) {
        next.delete(index);
      } else if (next.size < layout.legend.length - 1) {
        next.add(index);
      }
      return next;
    });
  };

  const handleCopyJson = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(code).then(
        () => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1600);
        },
        () => {},
      );
    }
  };

  return (
    <div
      ref={containerRef}
      data-chart-json="true"
      data-chart-type={activeSpec.type}
      data-chart-orientation={activeSpec.orientation}
      className="my-2 w-full min-w-0 rounded-lg border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--card)) p-3 text-foreground tabular-nums"
      style={{ contain: "layout style" }}
    >
      <div className="mb-1.5 flex items-start justify-between gap-2">
        <div className="min-w-0">
          {displayTitle ? (
            <div className="truncate text-sm font-semibold leading-snug text-foreground">
              {displayTitle}
            </div>
          ) : null}
          {activeSpec.subtitle ? (
            <div className="truncate text-xs text-muted-foreground">{activeSpec.subtitle}</div>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {!isFinal ? (
            <span className="text-xs text-muted-foreground">{t("chart.streaming")}</span>
          ) : (
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={copied ? t("chart.copiedJson") : t("chart.copyJson")}
              onClick={handleCopyJson}
            >
              {copied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
            </Button>
          )}
        </div>
      </div>

      {/* Fixed-height readout bar so hover/tap never shifts vertical layout */}
      <div
        data-chart-readout="true"
        className="mb-1.5 flex min-h-5 flex-wrap items-center gap-x-3 gap-y-0.5 text-xs tabular-nums text-muted-foreground"
      >
        {activeHit ? (
          <>
            <span className="font-medium text-foreground">{activeHit.title}</span>
            {activeHit.items.map((item, idx) => (
              <span key={`${item.name}-${idx}`} className="inline-flex items-center gap-1">
                <span
                  aria-hidden
                  className="inline-block size-2 rounded-full"
                  style={{ backgroundColor: resolveSeriesColor(item.color, item.colorIndex) }}
                />
                <span>{item.name}:</span>
                <span className="font-medium text-foreground">{item.value}</span>
              </span>
            ))}
          </>
        ) : (
          <span>
            {activeSpec.yLabel || activeSpec.xLabel
              ? [activeSpec.yLabel, activeSpec.xLabel].filter(Boolean).join(" · ")
              : t("chart.inspect")}
          </span>
        )}
      </div>

      {activeSpec.showLegend && layout.legend.length > 0 ? (
        <div className="mb-2 flex flex-wrap items-center gap-1.5" role="group" aria-label={t("chart.legend")}>
          {layout.legend.map((entry) => {
            const isHidden = hiddenSeries.has(entry.index);
            return (
              <button
                key={entry.index}
                type="button"
                data-chart-legend-item={entry.index}
                aria-pressed={!isHidden}
                onClick={() => toggleLegendIndex(entry.index)}
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md border-0 bg-(--surface-row-hover,var(--muted)) px-2 py-0.5 text-[12px] transition-opacity",
                  isHidden ? "opacity-40 line-through" : "opacity-100 hover:bg-(--surface-row-selected,var(--accent))",
                )}
              >
                <span
                  aria-hidden
                  className="inline-block size-2 rounded-sm"
                  style={{ backgroundColor: resolveSeriesColor(entry.color, entry.colorIndex) }}
                />
                <span className="max-w-[140px] truncate">{entry.name}</span>
              </button>
            );
          })}
        </div>
      ) : null}

      <svg
        role="img"
        aria-label={displayTitle || t(({ bar: "chart.bar", "grouped-bar": "chart.groupedBar", "stacked-bar": "chart.stackedBar", line: "chart.line", area: "chart.area", pie: "chart.pie", donut: "chart.donut", scatter: "chart.scatter" } as const)[activeSpec.type])}
        viewBox={layout.viewBox}
        width="100%"
        height={layout.height}
        className="block w-full select-none overflow-visible"
        onPointerLeave={() => setActiveHitId(null)}
      >
        {/* Grid lines */}
        {layout.gridLines.map((gl, idx) => (
          <line
            key={`gl-${idx}`}
            x1={gl.x1}
            y1={gl.y1}
            x2={gl.x2}
            y2={gl.y2}
            stroke="var(--border)"
            strokeWidth={1}
            strokeOpacity={0.7}
          />
        ))}

        {/* Y axis ticks */}
        {layout.yTicks.map((tick, idx) => (
          <text
            key={`yt-${idx}`}
            x={layout.plotArea.x - 8}
            y={tick.pos + 3.5}
            textAnchor="end"
            fontSize={12}
            fill="var(--muted-foreground)"
          >
            {tick.label}
          </text>
        ))}

        {/* X axis ticks */}
        {layout.xTicks.map((tick, idx) => (
          <text
            key={`xt-${idx}`}
            x={tick.pos}
            y={layout.plotArea.y + layout.plotArea.height + 16}
            textAnchor="middle"
            fontSize={12}
            fill="var(--muted-foreground)"
          >
            {tick.label}
          </text>
        ))}

        {/* Bars */}
        {layout.bars.map((bar) => {
          const fill = resolveSeriesColor(bar.color, bar.colorIndex);
          const isHighlighted = activeHit?.pointIndex === bar.pointIndex;
          return (
            <g key={`bar-${bar.seriesIndex}-${bar.pointIndex}`}>
              <rect
                x={bar.x}
                y={bar.y}
                width={bar.width}
                height={bar.height}
                rx={bar.rx}
                fill={fill}
                fillOpacity={activeHit && !isHighlighted ? 0.55 : 0.92}
              />
              {activeSpec.showValues ? (
                <text
                  x={bar.valueLabelX}
                  y={bar.valueLabelY}
                  textAnchor={bar.valueLabelAnchor}
                  fontSize={12}
                  fill="var(--muted-foreground)"
                >
                  {bar.formattedValue}
                </text>
              ) : null}
            </g>
          );
        })}

        {/* Lines & Areas */}
        {layout.lines.map((line) => {
          const color = resolveSeriesColor(line.color, line.colorIndex);
          return (
            <g key={`line-${line.seriesIndex}`}>
              {line.areaPath ? (
                <path d={line.areaPath} fill={color} fillOpacity={0.18} stroke="none" />
              ) : null}
              {line.strokePath ? (
                <path
                  d={line.strokePath}
                  fill="none"
                  stroke={color}
                  strokeWidth={2}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              ) : null}
              {line.points.length <= 40
                ? line.points.map((pt) => {
                    const active = activeHit?.pointIndex === pt.pointIndex;
                    return (
                      <circle
                        key={`pt-${line.seriesIndex}-${pt.pointIndex}`}
                        cx={pt.x}
                        cy={pt.y}
                        r={active ? 5 : 3}
                        fill={color}
                        stroke="var(--card)"
                        strokeWidth={1.5}
                      />
                    );
                  })
                : null}
            </g>
          );
        })}

        {/* Pie & Donut slices */}
        {layout.slices.map((slice) => {
          const fill = resolveSeriesColor(slice.color, slice.colorIndex);
          const isHighlighted = activeHit?.pointIndex === slice.index;
          return (
            <path
              key={`slice-${slice.index}`}
              d={slice.path}
              fill={fill}
              fillOpacity={activeHit && !isHighlighted ? 0.6 : 0.95}
              stroke="var(--card)"
              strokeWidth={1.5}
              className="cursor-pointer"
              onPointerEnter={() => setActiveHitId(`slice-${slice.index}`)}
              onClick={() => setActiveHitId(`slice-${slice.index}`)}
            />
          );
        })}

        {layout.donutCenter ? (
          <g pointerEvents="none">
            <text
              x={layout.donutCenter.x}
              y={layout.donutCenter.y + 4}
              textAnchor="middle"
              fontSize={16}
              fontWeight={600}
              fill="var(--foreground)"
            >
              {layout.donutCenter.formattedTotal}
            </text>
          </g>
        ) : null}

        {/* Scatter points */}
        {layout.scatterPoints.map((pt) => {
          const fill = resolveSeriesColor(pt.color, pt.colorIndex);
          const isHighlighted =
            activeHit?.seriesIndex === pt.seriesIndex && activeHit?.pointIndex === pt.pointIndex;
          return (
            <circle
              key={`sc-${pt.seriesIndex}-${pt.pointIndex}`}
              cx={pt.x}
              cy={pt.y}
              r={isHighlighted ? pt.r + 2 : pt.r}
              fill={fill}
              fillOpacity={activeHit && !isHighlighted ? 0.45 : 0.9}
              stroke="var(--card)"
              strokeWidth={1}
            />
          );
        })}

        {/* Interactive invisible hit targets for non-pie charts */}
        {layout.slices.length === 0
          ? layout.hitTargets.map((hit) => (
              <rect
                key={hit.id}
                x={hit.x}
                y={hit.y}
                width={hit.width}
                height={hit.height}
                fill="transparent"
                className="cursor-pointer"
                onPointerEnter={() => setActiveHitId(hit.id)}
                onClick={() => setActiveHitId(hit.id)}
              />
            ))
          : null}
      </svg>

      {activeSpec.footer ? (
        <div className="mt-1.5 text-[12px] text-muted-foreground">{activeSpec.footer}</div>
      ) : null}
    </div>
  );
});
