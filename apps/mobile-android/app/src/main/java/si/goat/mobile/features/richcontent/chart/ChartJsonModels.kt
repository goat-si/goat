package si.goat.mobile.features.richcontent.chart

/**
 * Pure, zero-dependency structured chart-json model ported 1:1 from
 * `@goat2/shared/chartJson` (`packages/shared/src/chartJson.ts`).
 */

const val CHART_JSON_MAX_BYTES: Int = 64 * 1024
const val MAX_SERIES: Int = 12
const val MAX_POINTS: Int = 500
const val MAX_TOTAL_PRIMITIVES: Int = 2400
const val MAX_PIE_SLICES: Int = 24
const val MAX_TITLE_CHARS: Int = 120
const val MAX_LABEL_CHARS: Int = 48

val CHART_COLOR_TOKENS: List<String> = listOf(
    "--chart-1",
    "--chart-2",
    "--chart-3",
    "--chart-4",
    "--chart-5",
    "--chart-6",
)

val CHART_DEFAULT_PALETTE_LIGHT: List<String> = listOf(
    "#2563eb",
    "#0d9488",
    "#d97706",
    "#9333ea",
    "#e11d48",
    "#65a30d",
)

val CHART_DEFAULT_PALETTE_DARK: List<String> = listOf(
    "#60a5fa",
    "#2dd4bf",
    "#fbbf24",
    "#c084fc",
    "#fb7185",
    "#a3e635",
)

enum class ChartJsonType(val wireValue: String) {
    BAR("bar"),
    GROUPED_BAR("grouped-bar"),
    STACKED_BAR("stacked-bar"),
    LINE("line"),
    AREA("area"),
    PIE("pie"),
    DONUT("donut"),
    SCATTER("scatter"),
}

enum class ChartOrientation(val wireValue: String) {
    VERTICAL("vertical"),
    HORIZONTAL("horizontal"),
}

enum class ChartTextAnchor {
    START,
    MIDDLE,
    END,
}

data class NormalizedChartPoint(
    val x: Double,
    val y: Double,
    val label: String? = null,
)

data class NormalizedChartSeries(
    val name: String,
    val values: List<Double?>,
    val points: List<NormalizedChartPoint>? = null,
    val color: String? = null,
    val colorIndex: Int,
    val valuePrefix: String? = null,
    val valueSuffix: String? = null,
)

data class NormalizedChartSpec(
    val type: ChartJsonType,
    val orientation: ChartOrientation,
    val title: String? = null,
    val subtitle: String? = null,
    val footer: String? = null,
    val unit: String? = null,
    val xLabel: String? = null,
    val yLabel: String? = null,
    val showValues: Boolean = false,
    val showLegend: Boolean = false,
    val labels: List<String>,
    val series: List<NormalizedChartSeries>,
)

sealed interface ChartJsonParseResult {
    val ok: Boolean

    data class Ok(
        val spec: NormalizedChartSpec,
        val repaired: Boolean,
    ) : ChartJsonParseResult {
        override val ok: Boolean = true
    }

    data class Error(
        val reason: String,
    ) : ChartJsonParseResult {
        override val ok: Boolean = false
    }
}

data class ChartTick(
    val value: Double,
    val pos: Double,
    val label: String,
)

data class ChartBarPrimitive(
    val x: Double,
    val y: Double,
    val width: Double,
    val height: Double,
    val rx: Double,
    val seriesIndex: Int,
    val pointIndex: Int,
    val color: String? = null,
    val colorIndex: Int,
    val label: String,
    val seriesName: String,
    val value: Double,
    val formattedValue: String,
    val valueLabelX: Double,
    val valueLabelY: Double,
    val valueLabelAnchor: ChartTextAnchor,
)

data class ChartLinePointPrimitive(
    val x: Double,
    val y: Double,
    val pointIndex: Int,
    val label: String,
    val value: Double,
    val formattedValue: String,
)

data class ChartCanvasPoint(
    val x: Double,
    val y: Double,
)

data class ChartLineSegment(
    val points: List<ChartCanvasPoint>,
    val baselineY: Double? = null,
)

data class ChartLinePrimitive(
    val seriesIndex: Int,
    val seriesName: String,
    val color: String? = null,
    val colorIndex: Int,
    val strokePath: String,
    val areaPath: String? = null,
    val points: List<ChartLinePointPrimitive>,
    val segments: List<ChartLineSegment> = emptyList(),
)

data class ChartSlicePrimitive(
    val index: Int,
    val label: String,
    val value: Double,
    val percentage: Double,
    val formattedValue: String,
    val path: String,
    val color: String? = null,
    val colorIndex: Int,
    val centroidX: Double,
    val centroidY: Double,
    val startAngle: Double,
    val endAngle: Double,
    val innerRadius: Double,
    val outerRadius: Double,
    val centerX: Double = 0.0,
    val centerY: Double = 0.0,
)

data class ChartScatterPointPrimitive(
    val x: Double,
    val y: Double,
    val r: Double,
    val seriesIndex: Int,
    val pointIndex: Int,
    val seriesName: String,
    val label: String,
    val xVal: Double,
    val yVal: Double,
    val formattedX: String,
    val formattedY: String,
    val color: String? = null,
    val colorIndex: Int,
)

data class ChartLegendEntry(
    val index: Int,
    val name: String,
    val color: String? = null,
    val colorIndex: Int,
)

data class ChartHitReadoutItem(
    val name: String,
    val value: String,
    val color: String? = null,
    val colorIndex: Int,
)

data class ChartHitTarget(
    val id: String,
    val x: Double,
    val y: Double,
    val width: Double,
    val height: Double,
    val focusX: Double,
    val focusY: Double,
    val seriesIndex: Int,
    val pointIndex: Int,
    val title: String,
    val items: List<ChartHitReadoutItem>,
)

data class ChartGridLine(
    val x1: Double,
    val y1: Double,
    val x2: Double,
    val y2: Double,
)

data class ChartPlotArea(
    val x: Double,
    val y: Double,
    val width: Double,
    val height: Double,
)

data class ChartDonutCenter(
    val x: Double,
    val y: Double,
    val total: Double,
    val formattedTotal: String,
)

data class ChartLayoutModel(
    val type: ChartJsonType,
    val orientation: ChartOrientation,
    val width: Int,
    val height: Int,
    val viewBox: String,
    val plotArea: ChartPlotArea,
    val xTicks: List<ChartTick>,
    val yTicks: List<ChartTick>,
    val gridLines: List<ChartGridLine>,
    val bars: List<ChartBarPrimitive>,
    val lines: List<ChartLinePrimitive>,
    val slices: List<ChartSlicePrimitive>,
    val scatterPoints: List<ChartScatterPointPrimitive>,
    val legend: List<ChartLegendEntry>,
    val hitTargets: List<ChartHitTarget>,
    val donutCenter: ChartDonutCenter? = null,
)

data class ChartLayoutOptions(
    val height: Int? = null,
    val hiddenSeries: Set<Int>? = null,
)

data class NiceTicksResult(
    val min: Double,
    val max: Double,
    val step: Double,
    val values: List<Double>,
)

/**
 * Formats a selected hit target into the canonical RN readout string (`NativeChartCard.tsx:76-81`).
 */
fun formatReadoutText(target: ChartHitTarget): String {
    val parts = target.items.map { item ->
        if (item.name == target.title) item.value else "${item.name}: ${item.value}"
    }
    return "${target.title} | ${parts.joinToString(", ")}"
}
