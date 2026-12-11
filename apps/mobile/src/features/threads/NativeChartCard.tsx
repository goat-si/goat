import {
  CHART_COLOR_TOKENS,
  CHART_DEFAULT_PALETTE_DARK,
  CHART_DEFAULT_PALETTE_LIGHT,
  computeChartHeight,
  computeChartLayout,
  formatChartValue,
  parseChartJson,
  type ChartHitTarget,
  type NormalizedChartSpec,
} from "@goat2/shared/chartJson";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Platform, Pressable, View, type LayoutChangeEvent } from "react-native";
import { Circle, G, Line, Path, Rect, Svg, Text as SvgText } from "react-native-svg";

import { AppText as Text } from "../../components/ui/AppText";
import { mobileHtmlRenderTheme, type MobileHtmlRenderTheme } from "../../lib/htmlRenderTheme";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";

export const NATIVE_CHART_SKELETON_HEIGHT = 240;
export const NATIVE_CHART_DEFAULT_WIDTH = 320;
const MIN_TOUCH_HIT_SIZE = 44;

export interface NativeChartCardProps {
  readonly rawJson: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly initialWidth?: number | undefined;
  readonly renderFallback?: ((rawJson: string) => ReactNode) | undefined;
}

interface ResolvedChartColors {
  readonly palette: ReadonlyArray<string>;
  readonly foreground: string;
  readonly mutedForeground: string;
  readonly grid: string;
  readonly card: string;
}

function useNativeChartTheme(): MobileHtmlRenderTheme {
  const { themeId, themeAppearance, themeVariables, systemColorsActive } =
    useAppearancePreferences();

  return useMemo(
    () =>
      mobileHtmlRenderTheme({
        themeId,
        appearance: themeAppearance,
        variables: themeVariables,
        systemColors: systemColorsActive,
        platform: Platform.OS,
      }),
    [themeId, themeAppearance, themeVariables, systemColorsActive],
  );
}

function resolveThemeColors(theme: MobileHtmlRenderTheme): ResolvedChartColors {
  const defaults =
    theme.appearance === "light" ? CHART_DEFAULT_PALETTE_LIGHT : CHART_DEFAULT_PALETTE_DARK;
  const palette = CHART_COLOR_TOKENS.map(
    (token, index) => theme.variables[token] ?? defaults[index] ?? defaults[0],
  );
  const foreground = theme.variables["--foreground"] ?? "currentColor";
  const mutedForeground = theme.variables["--muted-foreground"] ?? foreground;
  const grid = theme.variables["--border"] ?? mutedForeground;
  const card = theme.variables["--card"] ?? "transparent";
  return { palette, foreground, mutedForeground, grid, card };
}

function resolveSeriesColor(
  explicitColor: string | undefined,
  colorIndex: number,
  palette: ReadonlyArray<string>,
): string {
  if (explicitColor) return explicitColor;
  const safeIndex = ((colorIndex % palette.length) + palette.length) % palette.length;
  return palette[safeIndex] ?? palette[0] ?? "currentColor";
}

function formatReadoutText(target: ChartHitTarget): string {
  const parts = target.items.map((item) =>
    item.name === target.title ? item.value : `${item.name}: ${item.value}`,
  );
  return `${target.title} | ${parts.join(", ")}`;
}

export function NativeChartCard(props: NativeChartCardProps) {
  const theme = useNativeChartTheme();
  const [containerWidth, setContainerWidth] = useState<number>(() =>
    Math.max(240, Math.round(props.initialWidth ?? NATIVE_CHART_DEFAULT_WIDTH)),
  );
  const [hiddenSeries, setHiddenSeries] = useState<ReadonlySet<number>>(() => new Set());
  const [selectedTargetId, setSelectedTargetId] = useState<string | null>(null);
  const [lastValidSpec, setLastValidSpec] = useState<NormalizedChartSpec | null>(null);

  const parseResult = useMemo(
    () => parseChartJson(props.rawJson, { streaming: !props.isFinal }),
    [props.rawJson, props.isFinal],
  );

  useEffect(() => {
    if (!props.isFinal && parseResult.ok) {
      setLastValidSpec(parseResult.spec);
    }
  }, [props.isFinal, parseResult]);

  const activeSpec: NormalizedChartSpec | null = props.isFinal
    ? parseResult.ok
      ? parseResult.spec
      : null
    : parseResult.ok
      ? parseResult.spec
      : lastValidSpec;

  const { layout, colors, svgHeight } = useMemo(() => {
    const resolvedColors = resolveThemeColors(theme);
    if (!activeSpec) {
      return {
        layout: null,
        colors: resolvedColors,
        svgHeight: NATIVE_CHART_SKELETON_HEIGHT,
      };
    }
    const nextHeight = computeChartHeight(activeSpec);
    const nextLayout = computeChartLayout(activeSpec, containerWidth, {
      height: nextHeight,
      hiddenSeries,
    });
    return {
      layout: nextLayout,
      colors: resolvedColors,
      svgHeight: nextLayout.height,
    };
  }, [activeSpec, containerWidth, hiddenSeries, theme]);

  const handlePlotLayout = useCallback((event: LayoutChangeEvent) => {
    const measured = Math.round(event.nativeEvent.layout.width);
    if (measured >= 200) {
      setContainerWidth((prev) => (Math.abs(prev - measured) >= 2 ? measured : prev));
    }
  }, []);

  const handleToggleSeries = useCallback((seriesIndex: number) => {
    setHiddenSeries((prev) => {
      const next = new Set(prev);
      if (next.has(seriesIndex)) {
        next.delete(seriesIndex);
      } else {
        next.add(seriesIndex);
      }
      return next;
    });
    setSelectedTargetId(null);
  }, []);

  const handleSelectTarget = useCallback((targetId: string) => {
    setSelectedTargetId((prev) => (prev === targetId ? null : targetId));
  }, []);

  const selectedTarget = useMemo(() => {
    if (!layout || !selectedTargetId) return null;
    return layout.hitTargets.find((target) => target.id === selectedTargetId) ?? null;
  }, [layout, selectedTargetId]);

  // Invalid final chart-json -> clean code fallback.
  if (props.isFinal && !activeSpec) {
    if (props.renderFallback) {
      return <>{props.renderFallback(props.rawJson)}</>;
    }
    return (
      <View
        accessibilityRole="text"
        accessibilityLabel="Chart JSON code fallback"
        className="my-2 w-full rounded-xl border border-border bg-md-code-bg p-3"
      >
        <Text className="font-mono text-xs text-md-code-text">{props.rawJson}</Text>
      </View>
    );
  }

  // Streaming skeleton before first valid frame (fixed 240px height, zero LegendList jump).
  if (!activeSpec || !layout) {
    const skeletonTitle = props.title?.trim() || "Chart";
    return (
      <View
        accessibilityRole="summary"
        accessibilityLabel={`Loading ${skeletonTitle}`}
        className="my-2 w-full rounded-xl border border-border bg-card p-3"
      >
        <View className="mb-2 flex-row items-center justify-between gap-2">
          <Text className="min-w-0 shrink font-goat-medium text-sm text-foreground" numberOfLines={1}>
            {skeletonTitle}
          </Text>
          <Text className="text-xs text-foreground-muted">Streaming...</Text>
        </View>
        <View
          style={{ height: NATIVE_CHART_SKELETON_HEIGHT }}
          className="w-full items-center justify-center rounded-lg bg-subtle"
        >
          <Text className="text-xs text-foreground-muted">Preparing chart...</Text>
        </View>
      </View>
    );
  }

  const displayTitle = activeSpec.title ?? props.title?.trim();
  const isPieLike = activeSpec.type === "pie" || activeSpec.type === "donut";
  const allHidden =
    layout.legend.length > 0 && layout.legend.every((entry) => hiddenSeries.has(entry.index));

  return (
    <View
      accessibilityRole="summary"
      accessibilityLabel={displayTitle ? `${displayTitle} chart` : `${activeSpec.type} chart`}
      className="my-2 w-full rounded-xl border border-border bg-card p-3"
    >
      {displayTitle || activeSpec.subtitle || !props.isFinal ? (
        <View className="mb-2 flex-row items-start justify-between gap-2">
          <View className="min-w-0 flex-1">
            {displayTitle ? (
              <Text className="font-goat-semibold text-sm text-foreground" numberOfLines={2}>
                {displayTitle}
              </Text>
            ) : null}
            {activeSpec.subtitle ? (
              <Text className="mt-0.5 text-xs text-foreground-muted" numberOfLines={2}>
                {activeSpec.subtitle}
              </Text>
            ) : null}
          </View>
          {!props.isFinal ? (
            <View className="rounded-full bg-subtle px-2 py-0.5">
              <Text className="text-xs text-foreground-muted">Live</Text>
            </View>
          ) : null}
        </View>
      ) : null}

      <View className="mb-2 min-h-7 justify-center rounded-lg bg-subtle px-2.5 py-1">
        {selectedTarget ? (
          <View className="flex-row flex-wrap items-center gap-x-3 gap-y-1">
            <Text className="font-goat-medium text-xs text-foreground" numberOfLines={1}>
              {selectedTarget.title}
            </Text>
            {selectedTarget.items.map((item, idx) => (
              <View
                key={`${selectedTarget.id}-${item.name}-${idx}`}
                className="flex-row items-center gap-1"
              >
                <View
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: 4,
                    backgroundColor: resolveSeriesColor(item.color, item.colorIndex, colors.palette),
                  }}
                />
                <Text className="text-xs text-foreground-muted">
                  {item.name === selectedTarget.title ? item.value : `${item.name}: ${item.value}`}
                </Text>
              </View>
            ))}
          </View>
        ) : (
          <Text className="text-xs text-foreground-muted" numberOfLines={1}>
            {allHidden
              ? "All series hidden. Tap a legend item to restore."
              : activeSpec.yLabel
                ? `${activeSpec.yLabel} (tap chart to inspect)`
                : "Tap a data point to inspect"}
          </Text>
        )}
      </View>

      <View
        onLayout={handlePlotLayout}
        style={{ height: svgHeight }}
        className="w-full overflow-hidden"
      >
        <Svg
          width={layout.width}
          height={layout.height}
          viewBox={layout.viewBox}
          accessibilityLabel={
            selectedTarget
              ? formatReadoutText(selectedTarget)
              : displayTitle
                ? `${displayTitle} visualization`
                : `${activeSpec.type} visualization`
          }
        >
          {/* Grid lines */}
          <G>
            {layout.gridLines.map((gridLine, index) => (
              <Line
                key={`grid-${index}`}
                x1={gridLine.x1}
                y1={gridLine.y1}
                x2={gridLine.x2}
                y2={gridLine.y2}
                stroke={colors.grid}
                strokeWidth={1}
                strokeOpacity={0.55}
              />
            ))}
          </G>

          {/* Y axis ticks */}
          <G>
            {layout.yTicks.map((tick, index) => (
              <SvgText
                key={`ytick-${index}`}
                x={layout.plotArea.x - 6}
                y={tick.pos + 4}
                textAnchor="end"
                fontSize={12}
                fill={colors.mutedForeground}
              >
                {tick.label}
              </SvgText>
            ))}
          </G>

          {/* X axis ticks */}
          <G>
            {layout.xTicks.map((tick, index) => (
              <SvgText
                key={`xtick-${index}`}
                x={tick.pos}
                y={layout.plotArea.y + layout.plotArea.height + 16}
                textAnchor="middle"
                fontSize={12}
                fill={colors.mutedForeground}
              >
                {tick.label}
              </SvgText>
            ))}
          </G>

          {/* Optional X axis title */}
          {activeSpec.xLabel && !isPieLike ? (
            <SvgText
              x={layout.plotArea.x + layout.plotArea.width / 2}
              y={layout.height - 4}
              textAnchor="middle"
              fontSize={12}
              fill={colors.mutedForeground}
            >
              {activeSpec.xLabel}
            </SvgText>
          ) : null}

          {/* Selection focus guide line for cartesian charts */}
          {selectedTarget && !isPieLike ? (
            activeSpec.orientation === "horizontal" ? (
              <Line
                x1={layout.plotArea.x}
                y1={selectedTarget.focusY}
                x2={layout.plotArea.x + layout.plotArea.width}
                y2={selectedTarget.focusY}
                stroke={colors.mutedForeground}
                strokeWidth={1}
                strokeDasharray="3,3"
              />
            ) : (
              <Line
                x1={selectedTarget.focusX}
                y1={layout.plotArea.y}
                x2={selectedTarget.focusX}
                y2={layout.plotArea.y + layout.plotArea.height}
                stroke={colors.mutedForeground}
                strokeWidth={1}
                strokeDasharray="3,3"
              />
            )
          ) : null}

          {/* Bar / Grouped Bar / Stacked Bar */}
          {layout.bars.length > 0 ? (
            <G>
              {layout.bars.map((bar) => {
                const fill = resolveSeriesColor(bar.color, bar.colorIndex, colors.palette);
                const isSelected =
                  selectedTarget !== null && selectedTarget.pointIndex === bar.pointIndex;
                return (
                  <G key={`bar-${bar.seriesIndex}-${bar.pointIndex}`}>
                    <Rect
                      x={bar.x}
                      y={bar.y}
                      width={bar.width}
                      height={bar.height}
                      rx={bar.rx}
                      fill={fill}
                      fillOpacity={selectedTarget === null || isSelected ? 0.94 : 0.45}
                    />
                    {activeSpec.showValues ? (
                      <SvgText
                        x={bar.valueLabelX}
                        y={bar.valueLabelY}
                        textAnchor={bar.valueLabelAnchor}
                        fontSize={12}
                        fill={colors.foreground}
                      >
                        {bar.formattedValue}
                      </SvgText>
                    ) : null}
                  </G>
                );
              })}
            </G>
          ) : null}

          {/* Line / Area */}
          {layout.lines.length > 0 ? (
            <G>
              {layout.lines.map((line) => {
                const stroke = resolveSeriesColor(line.color, line.colorIndex, colors.palette);
                const showMarkers = line.points.length <= 48;
                return (
                  <G key={`line-${line.seriesIndex}`}>
                    {line.areaPath ? (
                      <Path d={line.areaPath} fill={stroke} fillOpacity={0.18} />
                    ) : null}
                    {line.strokePath ? (
                      <Path
                        d={line.strokePath}
                        fill="none"
                        stroke={stroke}
                        strokeWidth={2.2}
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    ) : null}
                    {line.points.map((point) => {
                      const isSelected =
                        selectedTarget !== null && selectedTarget.pointIndex === point.pointIndex;
                      if (!showMarkers && !isSelected) return null;
                      return (
                        <Circle
                          key={`pt-${line.seriesIndex}-${point.pointIndex}`}
                          cx={point.x}
                          cy={point.y}
                          r={isSelected ? 5 : 3}
                          fill={stroke}
                          stroke={colors.card}
                          strokeWidth={1.5}
                        />
                      );
                    })}
                  </G>
                );
              })}
            </G>
          ) : null}

          {/* Pie / Donut */}
          {layout.slices.length > 0 ? (
            <G>
              {layout.slices.map((slice) => {
                const fill = resolveSeriesColor(slice.color, slice.colorIndex, colors.palette);
                const targetId = `slice-${slice.index}`;
                const isSelected = selectedTarget?.id === targetId;
                return (
                  <Path
                    key={targetId}
                    d={slice.path}
                    fill={fill}
                    fillOpacity={selectedTarget === null || isSelected ? 0.95 : 0.45}
                    stroke={colors.card}
                    strokeWidth={isSelected ? 2.5 : 1.5}
                    onPress={() => handleSelectTarget(targetId)}
                  />
                );
              })}
              {layout.donutCenter ? (
                <SvgText
                  x={layout.donutCenter.x}
                  y={layout.donutCenter.y + 4}
                  textAnchor="middle"
                  fontSize={14}
                  fontWeight="600"
                  fill={colors.foreground}
                >
                  {layout.donutCenter.formattedTotal ||
                    formatChartValue(layout.donutCenter.total, activeSpec.unit)}
                </SvgText>
              ) : null}
            </G>
          ) : null}

          {/* Scatter */}
          {layout.scatterPoints.length > 0 ? (
            <G>
              {layout.scatterPoints.map((point) => {
                const fill = resolveSeriesColor(point.color, point.colorIndex, colors.palette);
                const targetId = `scatter-${point.seriesIndex}-${point.pointIndex}`;
                const isSelected = selectedTarget?.id === targetId;
                return (
                  <Circle
                    key={targetId}
                    cx={point.x}
                    cy={point.y}
                    r={isSelected ? point.r + 2 : point.r}
                    fill={fill}
                    fillOpacity={selectedTarget === null || isSelected ? 0.88 : 0.4}
                    stroke={colors.card}
                    strokeWidth={1.5}
                  />
                );
              })}
            </G>
          ) : null}

          {/* Transparent interactive tap targets (>= 44px touch target floor) */}
          {!isPieLike && layout.hitTargets.length > 0 ? (
            <G>
              {layout.hitTargets.map((target) => {
                const hitW = Math.max(MIN_TOUCH_HIT_SIZE, target.width);
                const hitH = Math.max(MIN_TOUCH_HIT_SIZE, target.height);
                const hitX = Math.max(
                  0,
                  Math.min(layout.width - hitW, target.x - (hitW - target.width) / 2),
                );
                const hitY = Math.max(
                  0,
                  Math.min(layout.height - hitH, target.y - (hitH - target.height) / 2),
                );
                return (
                  <Rect
                    key={`hit-${target.id}`}
                    x={hitX}
                    y={hitY}
                    width={hitW}
                    height={hitH}
                    fill="transparent"
                    onPress={() => handleSelectTarget(target.id)}
                  />
                );
              })}
            </G>
          ) : null}
        </Svg>
      </View>

      {activeSpec.showLegend && layout.legend.length > 0 ? (
        <View className="mt-2 flex-row flex-wrap items-center gap-1.5">
          {layout.legend.map((entry) => {
            const isHidden = hiddenSeries.has(entry.index);
            const swatchColor = resolveSeriesColor(entry.color, entry.colorIndex, colors.palette);
            return (
              <Pressable
                key={`legend-${entry.index}`}
                accessibilityRole="button"
                accessibilityLabel={`Toggle ${entry.name}`}
                accessibilityState={{ selected: !isHidden }}
                onPress={() => handleToggleSeries(entry.index)}
                className="min-h-11 flex-row items-center gap-1.5 rounded-full border border-border bg-subtle px-3 py-2"
              >
                <View
                  style={{
                    width: 10,
                    height: 10,
                    borderRadius: 5,
                    backgroundColor: swatchColor,
                    opacity: isHidden ? 0.35 : 1,
                  }}
                />
                <Text
                  className={
                    isHidden
                      ? "text-xs text-foreground-muted line-through"
                      : "text-xs text-foreground"
                  }
                  numberOfLines={1}
                >
                  {entry.name}
                </Text>
              </Pressable>
            );
          })}
        </View>
      ) : null}

      {activeSpec.footer ? (
        <Text className="mt-2 text-xs text-foreground-muted" numberOfLines={2}>
          {activeSpec.footer}
        </Text>
      ) : null}
    </View>
  );
}
