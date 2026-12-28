// What the chart layout produces: the primitives, ticks, legend and hit targets a chart card draws.
import type { ChartJsonType, ChartOrientation } from "./chartJson.ts";

export interface ChartTick {
  readonly value: number;
  readonly pos: number;
  readonly label: string;
}

export interface ChartBarPrimitive {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly rx: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly label: string;
  readonly seriesName: string;
  readonly value: number;
  readonly formattedValue: string;
  readonly valueLabelX: number;
  readonly valueLabelY: number;
  readonly valueLabelAnchor: "start" | "middle" | "end";
}

export interface ChartLinePointPrimitive {
  readonly x: number;
  readonly y: number;
  readonly pointIndex: number;
  readonly label: string;
  readonly value: number;
  readonly formattedValue: string;
}

export interface ChartLinePrimitive {
  readonly seriesIndex: number;
  readonly seriesName: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly strokePath: string;
  readonly areaPath?: string | undefined;
  readonly points: ReadonlyArray<ChartLinePointPrimitive>;
}

export interface ChartSlicePrimitive {
  readonly index: number;
  readonly label: string;
  readonly value: number;
  readonly percentage: number;
  readonly formattedValue: string;
  readonly path: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
  readonly centroidX: number;
  readonly centroidY: number;
  readonly startAngle: number;
  readonly endAngle: number;
  readonly innerRadius: number;
  readonly outerRadius: number;
}

export interface ChartScatterPointPrimitive {
  readonly x: number;
  readonly y: number;
  readonly r: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly seriesName: string;
  readonly label: string;
  readonly xVal: number;
  readonly yVal: number;
  readonly formattedX: string;
  readonly formattedY: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartLegendEntry {
  readonly index: number;
  readonly name: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartHitReadoutItem {
  readonly name: string;
  readonly value: string;
  readonly color?: string | undefined;
  readonly colorIndex: number;
}

export interface ChartHitTarget {
  readonly id: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly focusX: number;
  readonly focusY: number;
  readonly seriesIndex: number;
  readonly pointIndex: number;
  readonly title: string;
  readonly items: ReadonlyArray<ChartHitReadoutItem>;
}

export interface ChartGridLine {
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
}

export interface ChartLayoutModel {
  readonly type: ChartJsonType;
  readonly orientation: ChartOrientation;
  readonly width: number;
  readonly height: number;
  readonly viewBox: string;
  readonly plotArea: {
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
  };
  readonly xTicks: ReadonlyArray<ChartTick>;
  readonly yTicks: ReadonlyArray<ChartTick>;
  readonly gridLines: ReadonlyArray<ChartGridLine>;
  readonly bars: ReadonlyArray<ChartBarPrimitive>;
  readonly lines: ReadonlyArray<ChartLinePrimitive>;
  readonly slices: ReadonlyArray<ChartSlicePrimitive>;
  readonly scatterPoints: ReadonlyArray<ChartScatterPointPrimitive>;
  readonly legend: ReadonlyArray<ChartLegendEntry>;
  readonly hitTargets: ReadonlyArray<ChartHitTarget>;
  readonly donutCenter?:
    | {
        readonly x: number;
        readonly y: number;
        readonly total: number;
        readonly formattedTotal: string;
      }
    | undefined;
}

export interface ChartLayoutOptions {
  readonly height?: number | undefined;
  readonly hiddenSeries?: ReadonlySet<number> | undefined;
}
