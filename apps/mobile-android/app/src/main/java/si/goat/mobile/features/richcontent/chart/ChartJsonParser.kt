package si.goat.mobile.features.richcontent.chart

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.genui.GenUiJsonValue

/**
 * Structured `chart-json` parser and normalizer routing through Rust Wave-2 `rich_parse_chart_json`
 * (`wire_rich_ffi`) when native UniFFI is bound, with a compact pure-Kotlin fallback for headless
 * JVM tests matching `packages/shared/src/chartJson.ts`.
 */

private val SAFE_HEX_COLOR_RE = Regex("^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$")
private val MULTI_WHITESPACE_RE = Regex("\\s+")
private val TYPE_SEP_RE = Regex("[_\\s]+")
private val DEFAULT_X_KEYS = setOf("label", "name", "category", "x", "date", "month", "quarter")
private val BANNED_CHART_KEYS = setOf("__proto__", "constructor", "prototype")

fun parseChartJson(raw: String, streaming: Boolean = false): ChartJsonParseResult {
    RustWave2RichContentAdapter.parseChartJsonOrNull(raw, streaming)?.let { return it }

    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return ChartJsonParseResult.Error("Empty chart-json block")
    if (trimmed.toByteArray(Charsets.UTF_8).size > CHART_JSON_MAX_BYTES) {
        return ChartJsonParseResult.Error("Chart JSON exceeds $CHART_JSON_MAX_BYTES byte limit")
    }

    val strict = safeReadJson(trimmed)
    if (strict is RawJsonReadResult.Ok) {
        return when (val normalized = normalizeParsedSpec(strict.value)) {
            is ChartJsonParseResult.Ok -> normalized.copy(repaired = false)
            is ChartJsonParseResult.Error -> normalized
        }
    }

    if (streaming) {
        val repairedStr = tryRepairPartialJson(trimmed)
        if (repairedStr != null) {
            val repaired = safeReadJson(repairedStr, maxBytes = CHART_JSON_MAX_BYTES + CHART_MAX_JSON_DEPTH + 4)
            if (repaired is RawJsonReadResult.Ok) {
                val normalized = normalizeParsedSpec(repaired.value)
                if (normalized is ChartJsonParseResult.Ok) return normalized.copy(repaired = true)
            }
        }
    }
    return ChartJsonParseResult.Error((strict as RawJsonReadResult.Error).message)
}

private fun GenUiJsonValue.Obj.getOwn(key: String): GenUiJsonValue? =
    if (key in BANNED_CHART_KEYS) null else entries[key]

private fun sanitizeColor(value: GenUiJsonValue?): String? =
    (value as? GenUiJsonValue.Str)?.value?.trim()?.takeIf { SAFE_HEX_COLOR_RE.matches(it) }

private fun clampRawString(value: String, maxChars: Int): String? =
    MULTI_WHITESPACE_RE.replace(value, " ").trim().takeIf { it.isNotEmpty() }?.take(maxChars)

private fun clampString(value: GenUiJsonValue?, maxChars: Int): String? =
    (value as? GenUiJsonValue.Str)?.value?.let { clampRawString(it, maxChars) }

private fun readFiniteNumber(value: GenUiJsonValue?): Double? = when (value) {
    is GenUiJsonValue.Num -> value.value?.takeIf { it.isFinite() }
    is GenUiJsonValue.Str -> value.value.trim().toDoubleOrNull()?.takeIf { it.isFinite() }
    else -> null
}

private fun readLabelValue(value: GenUiJsonValue?, fallbackIndex: Int): String = when (value) {
    is GenUiJsonValue.Str -> clampString(value, MAX_LABEL_CHARS)
    is GenUiJsonValue.Num -> value.value?.takeIf { it.isFinite() }?.let { v ->
        if (v == floor(v) && v >= Long.MIN_VALUE.toDouble() && v <= Long.MAX_VALUE.toDouble()) v.toLong().toString()
        else v.toString()
    }
    else -> null
} ?: "#${fallbackIndex + 1}"

private fun buildSeries(
    entry: GenUiJsonValue.Obj,
    fallbackName: String,
    sIdx: Int,
    values: List<Double?>,
    points: List<NormalizedChartPoint>? = null,
): NormalizedChartSeries = NormalizedChartSeries(
    name = clampString(entry.getOwn("name") ?: entry.getOwn("label"), MAX_LABEL_CHARS) ?: fallbackName,
    values = values,
    points = points,
    color = sanitizeColor(entry.getOwn("color")),
    colorIndex = sIdx % CHART_COLOR_TOKENS.size,
    valuePrefix = clampString(entry.getOwn("valuePrefix"), 16),
    valueSuffix = clampString(entry.getOwn("valueSuffix"), 16),
)

private fun normalizeChartType(rawObj: GenUiJsonValue.Obj): Pair<ChartJsonType, ChartOrientation>? {
    val typeStr = ((rawObj.getOwn("type") ?: rawObj.getOwn("chartType")) as? GenUiJsonValue.Str)?.value ?: return null
    val key = TYPE_SEP_RE.replace(typeStr.trim().lowercase(), "-")
    var orientation = ChartOrientation.VERTICAL
    val type = when (key) {
        "bar", "column" -> ChartJsonType.BAR
        "horizontal-bar", "hbar" -> { orientation = ChartOrientation.HORIZONTAL; ChartJsonType.BAR }
        "grouped-bar", "grouped-column" -> ChartJsonType.GROUPED_BAR
        "stacked-bar", "stacked-column" -> ChartJsonType.STACKED_BAR
        "line" -> ChartJsonType.LINE
        "area" -> ChartJsonType.AREA
        "pie" -> ChartJsonType.PIE
        "donut", "doughnut" -> ChartJsonType.DONUT
        "scatter" -> ChartJsonType.SCATTER
        else -> return null
    }
    val isBarLike = type == ChartJsonType.BAR || type == ChartJsonType.GROUPED_BAR || type == ChartJsonType.STACKED_BAR
    val orientationStr = (rawObj.getOwn("orientation") as? GenUiJsonValue.Str)?.value?.trim()?.lowercase()
    val layoutStr = (rawObj.getOwn("layout") as? GenUiJsonValue.Str)?.value?.trim()?.lowercase()
    val isHorizontalFlag = (rawObj.getOwn("horizontal") as? GenUiJsonValue.Bool)?.value == true
    if (isBarLike && (orientationStr == "horizontal" || isHorizontalFlag || layoutStr == "vertical")) {
        orientation = ChartOrientation.HORIZONTAL
    }
    if (!isBarLike) orientation = ChartOrientation.VERTICAL
    return type to orientation
}

private fun normalizeParsedSpec(rawValue: GenUiJsonValue): ChartJsonParseResult {
    val rawObj = rawValue as? GenUiJsonValue.Obj ?: return ChartJsonParseResult.Error("Chart JSON root must be an object")
    val meta = rawObj.getOwn("meta") as? GenUiJsonValue.Obj
    val (type, orientation) = normalizeChartType(rawObj)
        ?: return ChartJsonParseResult.Error("Unsupported or missing chart type")

    val title = clampString(rawObj.getOwn("title") ?: meta?.getOwn("title"), MAX_TITLE_CHARS)
    val subtitle = clampString(
        rawObj.getOwn("subtitle") ?: rawObj.getOwn("description") ?: meta?.getOwn("description") ?: meta?.getOwn("subtitle"),
        MAX_TITLE_CHARS,
    )
    val footer = clampString(rawObj.getOwn("footer") ?: meta?.getOwn("footer"), MAX_TITLE_CHARS)
    val unit = clampString(rawObj.getOwn("unit") ?: rawObj.getOwn("valueSuffix") ?: meta?.getOwn("unit"), MAX_LABEL_CHARS)
    val xLabel = clampString(rawObj.getOwn("xLabel") ?: rawObj.getOwn("xAxisLabel") ?: meta?.getOwn("xAxisLabel"), MAX_LABEL_CHARS)
    val yLabel = clampString(rawObj.getOwn("yLabel") ?: rawObj.getOwn("yAxisLabel") ?: meta?.getOwn("yAxisLabel"), MAX_LABEL_CHARS)
    val showValues = (rawObj.getOwn("showValues") as? GenUiJsonValue.Bool)?.value == true
    val explicitLegend = (rawObj.getOwn("showLegend") as? GenUiJsonValue.Bool)?.value

    val rawData = (rawObj.getOwn("data") as? GenUiJsonValue.Arr)?.items?.filterIsInstance<GenUiJsonValue.Obj>()
    val rawSeries = (rawObj.getOwn("series") as? GenUiJsonValue.Arr)?.items?.filterIsInstance<GenUiJsonValue.Obj>()
    val rawSlices = (rawObj.getOwn("slices") as? GenUiJsonValue.Arr)?.items?.filterIsInstance<GenUiJsonValue.Obj>()
    val xKey = clampString(rawObj.getOwn("xKey") ?: rawObj.getOwn("nameKey") ?: rawObj.getOwn("labelKey"), MAX_LABEL_CHARS)
    val valueKey = clampString(rawObj.getOwn("valueKey") ?: rawObj.getOwn("yKey"), MAX_LABEL_CHARS)

    var labels = ((rawObj.getOwn("labels") as? GenUiJsonValue.Arr)?.items?.take(MAX_POINTS) ?: emptyList())
        .mapIndexed { idx, item -> readLabelValue(item, idx) }.toMutableList()
    var series = mutableListOf<NormalizedChartSeries>()

    when {
        type == ChartJsonType.SCATTER -> {
            if (!rawSeries.isNullOrEmpty()) {
                val limited = rawSeries.take(MAX_SERIES)
                val maxPts = min(MAX_POINTS, max(1, MAX_TOTAL_PRIMITIVES / max(1, limited.size)))
                limited.forEachIndexed { sIdx, entry ->
                    val points = buildScatterPoints((entry.getOwn("points") ?: entry.getOwn("data")) as? GenUiJsonValue.Arr, maxPts, xKey, valueKey)
                    if (points.isNotEmpty()) series += buildSeries(entry, "Series ${sIdx + 1}", sIdx, points.map { it.y }, points)
                }
            } else if (!rawData.isNullOrEmpty()) {
                val points = rawData.take(MAX_POINTS).mapNotNull { row ->
                    val x = readFiniteNumber(row.getOwn(xKey ?: "x"))
                    val y = readFiniteNumber(row.getOwn(valueKey ?: "y"))
                    if (x != null && y != null) NormalizedChartPoint(x, y, clampString(row.getOwn("label") ?: row.getOwn("name"), MAX_LABEL_CHARS)) else null
                }
                if (points.isNotEmpty()) series += NormalizedChartSeries(yLabel ?: title ?: "Points", points.map { it.y }, points, colorIndex = 0)
            }
        }
        !rawData.isNullOrEmpty() -> {
            val firstRow = rawData[0]
            val firstRowKeys = firstRow.entries.keys.filter { it !in BANNED_CHART_KEYS }
            val resolvedXKey = xKey
                ?: firstRowKeys.firstOrNull { it.lowercase() in DEFAULT_X_KEYS }
                ?: firstRowKeys.firstOrNull { firstRow.entries[it] is GenUiJsonValue.Str }
                ?: firstRowKeys.firstOrNull()
            val rows = rawData.take(MAX_POINTS)
            if (labels.isEmpty() && resolvedXKey != null) {
                labels = rows.mapIndexed { idx, row -> readLabelValue(row.getOwn(resolvedXKey), idx) }.toMutableList()
            }
            if (!rawSeries.isNullOrEmpty()) {
                val limited = rawSeries.take(MAX_SERIES)
                val maxPts = min(rows.size, min(MAX_POINTS, max(1, MAX_TOTAL_PRIMITIVES / max(1, limited.size))))
                labels = labels.take(maxPts).toMutableList()
                limited.forEachIndexed { sIdx, entry ->
                    val dataKey = clampString(entry.getOwn("dataKey") ?: entry.getOwn("key"), MAX_LABEL_CHARS)
                    val vals = (0 until maxPts).map { i -> if (dataKey != null) readFiniteNumber(rows[i].getOwn(dataKey)) else null }
                    series += buildSeries(entry, dataKey ?: "Series ${sIdx + 1}", sIdx, vals)
                }
            } else {
                val resolvedValueKey = valueKey ?: firstRowKeys.firstOrNull { k -> k != resolvedXKey && readFiniteNumber(firstRow.entries[k]) != null }
                if (resolvedValueKey != null) {
                    series += NormalizedChartSeries(
                        name = yLabel ?: clampRawString(resolvedValueKey, MAX_LABEL_CHARS) ?: "Value",
                        values = rows.map { readFiniteNumber(it.getOwn(resolvedValueKey)) },
                        colorIndex = 0,
                    )
                }
            }
        }
        !rawSlices.isNullOrEmpty() && (type == ChartJsonType.PIE || type == ChartJsonType.DONUT) -> {
            val limited = rawSlices.take(MAX_POINTS)
            labels = limited.mapIndexed { i, slice -> clampString(slice.getOwn("label") ?: slice.getOwn("name"), MAX_LABEL_CHARS) ?: "#${i + 1}" }.toMutableList()
            series += NormalizedChartSeries(title ?: "Share", limited.map { readFiniteNumber(it.getOwn("value")) }, colorIndex = 0)
        }
        !rawSeries.isNullOrEmpty() -> {
            val limited = rawSeries.take(MAX_SERIES)
            val maxPts = min(MAX_POINTS, max(1, MAX_TOTAL_PRIMITIVES / max(1, limited.size)))
            limited.forEachIndexed { sIdx, entry ->
                val vals = (((entry.getOwn("values") ?: entry.getOwn("data")) as? GenUiJsonValue.Arr)?.items?.take(maxPts) ?: emptyList()).map(::readFiniteNumber)
                series += buildSeries(entry, "Series ${sIdx + 1}", sIdx, vals)
            }
            if (labels.size > maxPts) labels = labels.take(maxPts).toMutableList()
        }
        else -> {
            val rawVals = rawObj.getOwn("values") as? GenUiJsonValue.Arr
            if (rawVals != null) {
                val limited = rawVals.items.take(MAX_POINTS)
                series += NormalizedChartSeries(yLabel ?: title ?: "Value", limited.map(::readFiniteNumber), color = sanitizeColor(rawObj.getOwn("color")), colorIndex = 0)
                if (labels.size > limited.size) labels = labels.take(limited.size).toMutableList()
            }
        }
    }

    if (type == ChartJsonType.PIE || type == ChartJsonType.DONUT) {
        val first = series.firstOrNull() ?: return ChartJsonParseResult.Error("Pie chart requires numeric values")
        val count = max(labels.size, first.values.size)
        val pairs = (0 until count).map { i -> (labels.getOrNull(i) ?: "#${i + 1}") to (first.values.getOrNull(i)?.takeIf { it > 0.0 } ?: 0.0) }
        if (pairs.none { it.second > 0.0 }) return ChartJsonParseResult.Error("Pie chart has no positive values")
        val finalPairs = if (pairs.size > MAX_PIE_SLICES) {
            val otherTotal = pairs.drop(MAX_PIE_SLICES - 1).sumOf { it.second }
            if (otherTotal > 0.0) pairs.take(MAX_PIE_SLICES - 1) + ("Other" to otherTotal) else pairs.take(MAX_PIE_SLICES - 1)
        } else pairs
        labels = finalPairs.map { it.first }.toMutableList()
        series = mutableListOf(first.copy(values = finalPairs.map { it.second }))
    } else if (type != ChartJsonType.SCATTER) {
        val maxLen = min(MAX_POINTS, max(labels.size, series.maxOfOrNull { it.values.size } ?: 0))
        if (maxLen == 0 || series.isEmpty()) return ChartJsonParseResult.Error("Chart has no data series")
        while (labels.size < maxLen) labels.add("#${labels.size + 1}")
        if (labels.size > maxLen) labels = labels.take(maxLen).toMutableList()
        series = series.map { s ->
            if (s.values.size == maxLen) s
            else s.copy(values = s.values.take(maxLen) + List((maxLen - s.values.size).coerceAtLeast(0)) { null })
        }.toMutableList()
    }

    val hasAnyValue = if (type == ChartJsonType.SCATTER) series.any { !it.points.isNullOrEmpty() } else series.any { s -> s.values.any { it != null } }
    if (!hasAnyValue) return ChartJsonParseResult.Error("Chart contains no finite numeric values")

    return ChartJsonParseResult.Ok(
        spec = NormalizedChartSpec(
            type = type,
            orientation = orientation,
            title = title,
            subtitle = subtitle,
            footer = footer,
            unit = unit,
            xLabel = xLabel,
            yLabel = yLabel,
            showValues = showValues,
            showLegend = explicitLegend ?: (type == ChartJsonType.PIE || type == ChartJsonType.DONUT || series.size > 1),
            labels = labels,
            series = series,
        ),
        repaired = false,
    )
}

private fun buildScatterPoints(
    rawPoints: GenUiJsonValue.Arr?,
    maxPts: Int,
    xKey: String?,
    valueKey: String?,
): List<NormalizedChartPoint> {
    if (rawPoints == null) return emptyList()
    return rawPoints.items.take(maxPts).mapNotNull { pt ->
        when {
            pt is GenUiJsonValue.Arr && pt.items.size >= 2 -> {
                val x = readFiniteNumber(pt.items[0])
                val y = readFiniteNumber(pt.items[1])
                if (x != null && y != null) NormalizedChartPoint(x, y) else null
            }
            pt is GenUiJsonValue.Obj -> {
                val x = readFiniteNumber(pt.getOwn(xKey ?: "x"))
                val y = readFiniteNumber(pt.getOwn(valueKey ?: "y"))
                if (x != null && y != null) NormalizedChartPoint(x, y, clampString(pt.getOwn("label") ?: pt.getOwn("name"), MAX_LABEL_CHARS)) else null
            }
            else -> null
        }
    }
}
