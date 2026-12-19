package si.goat.mobile.features.richcontent.chart

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/**
 * Structured `chart-json` parser and normalizer ported 1:1 from
 * `packages/shared/src/chartJson.ts` (`parseChartJson` and `normalizeParsedSpec`).
 */

private val SAFE_HEX_COLOR_RE =
    Regex("^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$")
private val MULTI_WHITESPACE_RE = Regex("\\s+")
private val TYPE_SEP_RE = Regex("[_\\s]+")
private val DEFAULT_X_KEYS = setOf("label", "name", "category", "x", "date", "month", "quarter")

fun parseChartJson(
    raw: String,
    streaming: Boolean = false,
): ChartJsonParseResult {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) {
        return ChartJsonParseResult.Error("Empty chart-json block")
    }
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
            val repaired = safeReadJson(repairedStr)
            if (repaired is RawJsonReadResult.Ok) {
                val normalized = normalizeParsedSpec(repaired.value)
                if (normalized is ChartJsonParseResult.Ok) {
                    return normalized.copy(repaired = true)
                }
            }
        }
    }

    val reason = (strict as RawJsonReadResult.Error).message
    return ChartJsonParseResult.Error(reason)
}

private fun ChartJsonValue.Obj.getOwn(key: String): ChartJsonValue? = entries[key]

private fun sanitizeColor(value: ChartJsonValue?): String? {
    val str = (value as? ChartJsonValue.Str)?.value ?: return null
    val trimmed = str.trim()
    return if (SAFE_HEX_COLOR_RE.matches(trimmed)) trimmed else null
}

private fun clampString(value: ChartJsonValue?, maxChars: Int): String? {
    val str = (value as? ChartJsonValue.Str)?.value ?: return null
    val trimmed = MULTI_WHITESPACE_RE.replace(str, " ").trim()
    if (trimmed.isEmpty()) return null
    return if (trimmed.length > maxChars) trimmed.substring(0, maxChars) else trimmed
}

private fun clampRawString(value: String, maxChars: Int): String? {
    val trimmed = MULTI_WHITESPACE_RE.replace(value, " ").trim()
    if (trimmed.isEmpty()) return null
    return if (trimmed.length > maxChars) trimmed.substring(0, maxChars) else trimmed
}

private fun readFiniteNumber(value: ChartJsonValue?): Double? = when (value) {
    is ChartJsonValue.Num -> if (value.value.isFinite()) value.value else null
    is ChartJsonValue.Str -> {
        val trimmed = value.value.trim()
        if (trimmed.isEmpty()) null else trimmed.toDoubleOrNull()?.takeIf { it.isFinite() }
    }
    else -> null
}

private fun formatRawNumericLabel(value: Double): String {
    if (value == floor(value) && value >= Long.MIN_VALUE.toDouble() && value <= Long.MAX_VALUE.toDouble()) {
        return value.toLong().toString()
    }
    return value.toString()
}

private data class ChartTypeInfo(
    val type: ChartJsonType,
    val orientation: ChartOrientation,
)

private fun normalizeChartType(
    rawType: ChartJsonValue?,
    rawOrientation: ChartJsonValue?,
    rawLayout: ChartJsonValue?,
    rawHorizontal: ChartJsonValue?,
): ChartTypeInfo? {
    val typeStr = (rawType as? ChartJsonValue.Str)?.value ?: return null
    val key = TYPE_SEP_RE.replace(typeStr.trim().lowercase(), "-")
    var orientation = ChartOrientation.VERTICAL
    val type = when (key) {
        "bar", "column" -> ChartJsonType.BAR
        "horizontal-bar", "hbar" -> {
            orientation = ChartOrientation.HORIZONTAL
            ChartJsonType.BAR
        }
        "grouped-bar", "grouped-column" -> ChartJsonType.GROUPED_BAR
        "stacked-bar", "stacked-column" -> ChartJsonType.STACKED_BAR
        "line" -> ChartJsonType.LINE
        "area" -> ChartJsonType.AREA
        "pie" -> ChartJsonType.PIE
        "donut", "doughnut" -> ChartJsonType.DONUT
        "scatter" -> ChartJsonType.SCATTER
        else -> return null
    }

    val orientationStr = (rawOrientation as? ChartJsonValue.Str)?.value?.trim()?.lowercase()
    val layoutStr = (rawLayout as? ChartJsonValue.Str)?.value?.trim()?.lowercase()
    val isHorizontalFlag = (rawHorizontal as? ChartJsonValue.Bool)?.value == true

    if (orientationStr == "horizontal") {
        orientation = ChartOrientation.HORIZONTAL
    } else if (isHorizontalFlag) {
        orientation = ChartOrientation.HORIZONTAL
    } else if (
        (type == ChartJsonType.BAR ||
            type == ChartJsonType.GROUPED_BAR ||
            type == ChartJsonType.STACKED_BAR) &&
        layoutStr == "vertical"
    ) {
        // charts_widget_v2 / Recharts convention: layout: "vertical" means horizontal bars.
        orientation = ChartOrientation.HORIZONTAL
    }

    if (type != ChartJsonType.BAR &&
        type != ChartJsonType.GROUPED_BAR &&
        type != ChartJsonType.STACKED_BAR
    ) {
        orientation = ChartOrientation.VERTICAL
    }

    return ChartTypeInfo(type = type, orientation = orientation)
}

private fun normalizeParsedSpec(rawValue: ChartJsonValue): ChartJsonParseResult {
    val rawObj = rawValue as? ChartJsonValue.Obj
        ?: return ChartJsonParseResult.Error("Chart JSON root must be an object")

    val meta = rawObj.getOwn("meta") as? ChartJsonValue.Obj

    val typeInfo = normalizeChartType(
        rawType = rawObj.getOwn("type") ?: rawObj.getOwn("chartType"),
        rawOrientation = rawObj.getOwn("orientation"),
        rawLayout = rawObj.getOwn("layout"),
        rawHorizontal = rawObj.getOwn("horizontal"),
    ) ?: return ChartJsonParseResult.Error("Unsupported or missing chart type")

    val title = clampString(rawObj.getOwn("title") ?: meta?.getOwn("title"), MAX_TITLE_CHARS)
    val subtitle = clampString(
        rawObj.getOwn("subtitle")
            ?: rawObj.getOwn("description")
            ?: meta?.getOwn("description")
            ?: meta?.getOwn("subtitle"),
        MAX_TITLE_CHARS,
    )
    val footer = clampString(rawObj.getOwn("footer") ?: meta?.getOwn("footer"), MAX_TITLE_CHARS)
    val unit = clampString(
        rawObj.getOwn("unit")
            ?: rawObj.getOwn("valueSuffix")
            ?: meta?.getOwn("unit"),
        MAX_LABEL_CHARS,
    )
    val xLabel = clampString(
        rawObj.getOwn("xLabel")
            ?: rawObj.getOwn("xAxisLabel")
            ?: meta?.getOwn("xAxisLabel"),
        MAX_LABEL_CHARS,
    )
    val yLabel = clampString(
        rawObj.getOwn("yLabel")
            ?: rawObj.getOwn("yAxisLabel")
            ?: meta?.getOwn("yAxisLabel"),
        MAX_LABEL_CHARS,
    )

    val showValues = (rawObj.getOwn("showValues") as? ChartJsonValue.Bool)?.value == true
    val explicitLegend = (rawObj.getOwn("showLegend") as? ChartJsonValue.Bool)?.value

    val rawData = (rawObj.getOwn("data") as? ChartJsonValue.Arr)
        ?.items
        ?.filterIsInstance<ChartJsonValue.Obj>()
    val rawSeries = (rawObj.getOwn("series") as? ChartJsonValue.Arr)
        ?.items
        ?.filterIsInstance<ChartJsonValue.Obj>()
    val rawSlices = (rawObj.getOwn("slices") as? ChartJsonValue.Arr)
        ?.items
        ?.filterIsInstance<ChartJsonValue.Obj>()

    val xKey = clampString(
        rawObj.getOwn("xKey") ?: rawObj.getOwn("nameKey") ?: rawObj.getOwn("labelKey"),
        MAX_LABEL_CHARS,
    )
    val valueKey = clampString(
        rawObj.getOwn("valueKey") ?: rawObj.getOwn("yKey"),
        MAX_LABEL_CHARS,
    )

    var labels = mutableListOf<String>()
    val rawLabels = rawObj.getOwn("labels") as? ChartJsonValue.Arr
    if (rawLabels != null) {
        val limit = min(rawLabels.items.size, MAX_POINTS)
        for (idx in 0 until limit) {
            val item = rawLabels.items[idx]
            val resolved = when (item) {
                is ChartJsonValue.Str -> clampString(item, MAX_LABEL_CHARS) ?: "#${idx + 1}"
                is ChartJsonValue.Num -> if (item.value.isFinite()) formatRawNumericLabel(item.value) else "#${idx + 1}"
                else -> "#${idx + 1}"
            }
            labels.add(resolved)
        }
    }

    var series = mutableListOf<NormalizedChartSeries>()

    if (typeInfo.type == ChartJsonType.SCATTER) {
        if (!rawSeries.isNullOrEmpty()) {
            val limitedSeries = rawSeries.take(MAX_SERIES)
            val maxPtsPerSeries = min(
                MAX_POINTS,
                max(1, MAX_TOTAL_PRIMITIVES / max(1, limitedSeries.size)),
            )
            for (sIdx in limitedSeries.indices) {
                val entry = limitedSeries[sIdx]
                val name = clampString(entry.getOwn("name") ?: entry.getOwn("label"), MAX_LABEL_CHARS)
                    ?: "Series ${sIdx + 1}"
                val color = sanitizeColor(entry.getOwn("color"))
                val valuePrefix = clampString(entry.getOwn("valuePrefix"), 16)
                val valueSuffix = clampString(entry.getOwn("valueSuffix"), 16)
                val rawPoints = (entry.getOwn("points") ?: entry.getOwn("data")) as? ChartJsonValue.Arr
                val points = mutableListOf<NormalizedChartPoint>()
                if (rawPoints != null) {
                    val limit = min(rawPoints.items.size, maxPtsPerSeries)
                    for (pIdx in 0 until limit) {
                        val pt = rawPoints.items[pIdx]
                        if (pt is ChartJsonValue.Arr && pt.items.size >= 2) {
                            val x = readFiniteNumber(pt.items[0])
                            val y = readFiniteNumber(pt.items[1])
                            if (x != null && y != null) {
                                points.add(NormalizedChartPoint(x = x, y = y))
                            }
                        } else if (pt is ChartJsonValue.Obj) {
                            val x = readFiniteNumber(pt.getOwn(xKey ?: "x"))
                            val y = readFiniteNumber(pt.getOwn(valueKey ?: "y"))
                            val ptLabel = clampString(pt.getOwn("label") ?: pt.getOwn("name"), MAX_LABEL_CHARS)
                            if (x != null && y != null) {
                                points.add(NormalizedChartPoint(x = x, y = y, label = ptLabel))
                            }
                        }
                    }
                }
                if (points.isNotEmpty()) {
                    series.add(
                        NormalizedChartSeries(
                            name = name,
                            values = points.map { it.y },
                            points = points,
                            color = color,
                            colorIndex = sIdx % CHART_COLOR_TOKENS.size,
                            valuePrefix = valuePrefix,
                            valueSuffix = valueSuffix,
                        ),
                    )
                }
            }
        } else if (!rawData.isNullOrEmpty()) {
            val points = mutableListOf<NormalizedChartPoint>()
            val limit = min(rawData.size, MAX_POINTS)
            for (i in 0 until limit) {
                val row = rawData[i]
                val x = readFiniteNumber(row.getOwn(xKey ?: "x"))
                val y = readFiniteNumber(row.getOwn(valueKey ?: "y"))
                val ptLabel = clampString(row.getOwn("label") ?: row.getOwn("name"), MAX_LABEL_CHARS)
                if (x != null && y != null) {
                    points.add(NormalizedChartPoint(x = x, y = y, label = ptLabel))
                }
            }
            if (points.isNotEmpty()) {
                series.add(
                    NormalizedChartSeries(
                        name = yLabel ?: title ?: "Points",
                        values = points.map { it.y },
                        points = points,
                        colorIndex = 0,
                    ),
                )
            }
        }
    } else if (!rawData.isNullOrEmpty()) {
        // charts_widget_v2 table format: `data: Record<string, string|number>[]`
        val firstRow = rawData[0]
        val firstRowKeys = firstRow.entries.keys.toList()
        val resolvedXKey = xKey
            ?: firstRowKeys.firstOrNull { it.lowercase() in DEFAULT_X_KEYS }
            ?: firstRowKeys.firstOrNull { firstRow.entries[it] is ChartJsonValue.Str }
            ?: firstRowKeys.firstOrNull()

        val sliceLimit = if (typeInfo.type == ChartJsonType.PIE || typeInfo.type == ChartJsonType.DONUT) {
            MAX_POINTS
        } else {
            min(MAX_POINTS, MAX_TOTAL_PRIMITIVES)
        }
        val rows = rawData.take(sliceLimit)

        if (labels.isEmpty() && resolvedXKey != null) {
            labels = rows.mapIndexed { idx, row ->
                when (val rawVal = row.getOwn(resolvedXKey)) {
                    is ChartJsonValue.Str -> clampString(rawVal, MAX_LABEL_CHARS) ?: "#${idx + 1}"
                    is ChartJsonValue.Num -> if (rawVal.value.isFinite()) formatRawNumericLabel(rawVal.value) else "#${idx + 1}"
                    else -> "#${idx + 1}"
                }
            }.toMutableList()
        }

        if (!rawSeries.isNullOrEmpty()) {
            val limitedSeries = rawSeries.take(MAX_SERIES)
            val maxPtsPerSeries = min(
                rows.size,
                min(MAX_POINTS, max(1, MAX_TOTAL_PRIMITIVES / max(1, limitedSeries.size))),
            )
            labels = labels.take(maxPtsPerSeries).toMutableList()
            for (sIdx in limitedSeries.indices) {
                val entry = limitedSeries[sIdx]
                val dataKey = clampString(entry.getOwn("dataKey") ?: entry.getOwn("key"), MAX_LABEL_CHARS)
                val name = clampString(entry.getOwn("name") ?: entry.getOwn("label"), MAX_LABEL_CHARS)
                    ?: dataKey
                    ?: "Series ${sIdx + 1}"
                val color = sanitizeColor(entry.getOwn("color"))
                val valuePrefix = clampString(entry.getOwn("valuePrefix"), 16)
                val valueSuffix = clampString(entry.getOwn("valueSuffix"), 16)
                val vals = ArrayList<Double?>(maxPtsPerSeries)
                for (i in 0 until maxPtsPerSeries) {
                    vals.add(if (dataKey != null) readFiniteNumber(rows[i].getOwn(dataKey)) else null)
                }
                series.add(
                    NormalizedChartSeries(
                        name = name,
                        values = vals,
                        color = color,
                        colorIndex = sIdx % CHART_COLOR_TOKENS.size,
                        valuePrefix = valuePrefix,
                        valueSuffix = valueSuffix,
                    ),
                )
            }
        } else {
            val resolvedValueKey = valueKey
                ?: firstRowKeys.firstOrNull { k -> k != resolvedXKey && readFiniteNumber(firstRow.entries[k]) != null }
            if (resolvedValueKey != null) {
                val vals = rows.map { row -> readFiniteNumber(row.getOwn(resolvedValueKey)) }
                series.add(
                    NormalizedChartSeries(
                        name = yLabel ?: clampRawString(resolvedValueKey, MAX_LABEL_CHARS) ?: "Value",
                        values = vals,
                        colorIndex = 0,
                    ),
                )
            }
        }
    } else if (!rawSlices.isNullOrEmpty() && (typeInfo.type == ChartJsonType.PIE || typeInfo.type == ChartJsonType.DONUT)) {
        val sliceLabels = mutableListOf<String>()
        val sliceVals = mutableListOf<Double?>()
        val limit = min(rawSlices.size, MAX_POINTS)
        for (i in 0 until limit) {
            val slice = rawSlices[i]
            sliceLabels.add(
                clampString(slice.getOwn("label") ?: slice.getOwn("name"), MAX_LABEL_CHARS) ?: "#${i + 1}",
            )
            sliceVals.add(readFiniteNumber(slice.getOwn("value")))
        }
        labels = sliceLabels
        series.add(
            NormalizedChartSeries(
                name = title ?: "Share",
                values = sliceVals,
                colorIndex = 0,
            ),
        )
    } else if (!rawSeries.isNullOrEmpty()) {
        val limitedSeries = rawSeries.take(MAX_SERIES)
        val maxPtsPerSeries = min(
            MAX_POINTS,
            max(1, MAX_TOTAL_PRIMITIVES / max(1, limitedSeries.size)),
        )
        for (sIdx in limitedSeries.indices) {
            val entry = limitedSeries[sIdx]
            val name = clampString(entry.getOwn("name") ?: entry.getOwn("label"), MAX_LABEL_CHARS)
                ?: "Series ${sIdx + 1}"
            val color = sanitizeColor(entry.getOwn("color"))
            val valuePrefix = clampString(entry.getOwn("valuePrefix"), 16)
            val valueSuffix = clampString(entry.getOwn("valueSuffix"), 16)
            val rawVals = (entry.getOwn("values") ?: entry.getOwn("data")) as? ChartJsonValue.Arr
            val vals = mutableListOf<Double?>()
            if (rawVals != null) {
                val limit = min(rawVals.items.size, maxPtsPerSeries)
                for (i in 0 until limit) {
                    vals.add(readFiniteNumber(rawVals.items[i]))
                }
            }
            series.add(
                NormalizedChartSeries(
                    name = name,
                    values = vals,
                    color = color,
                    colorIndex = sIdx % CHART_COLOR_TOKENS.size,
                    valuePrefix = valuePrefix,
                    valueSuffix = valueSuffix,
                ),
            )
        }
        if (labels.size > maxPtsPerSeries) {
            labels = labels.take(maxPtsPerSeries).toMutableList()
        }
    } else {
        val rawVals = rawObj.getOwn("values") as? ChartJsonValue.Arr
        if (rawVals != null) {
            val maxPts = min(rawVals.items.size, MAX_POINTS)
            val vals = ArrayList<Double?>(maxPts)
            for (i in 0 until maxPts) {
                vals.add(readFiniteNumber(rawVals.items[i]))
            }
            val color = sanitizeColor(rawObj.getOwn("color"))
            series.add(
                NormalizedChartSeries(
                    name = yLabel ?: title ?: "Value",
                    values = vals,
                    color = color,
                    colorIndex = 0,
                ),
            )
            if (labels.size > maxPts) {
                labels = labels.take(maxPts).toMutableList()
            }
        }
    }

    // Pie / donut normalization: clamp negatives to 0, merge tail > MAX_PIE_SLICES into "Other"
    if (typeInfo.type == ChartJsonType.PIE || typeInfo.type == ChartJsonType.DONUT) {
        val first = series.firstOrNull()
            ?: return ChartJsonParseResult.Error("Pie chart requires numeric values")
        val count = max(labels.size, first.values.size)
        val pairs = ArrayList<Pair<String, Double>>(count)
        for (i in 0 until count) {
            val v = first.values.getOrNull(i)
            val clamped = if (v != null && v > 0.0) v else 0.0
            val lbl = labels.getOrNull(i) ?: "#${i + 1}"
            pairs.add(lbl to clamped)
        }
        if (pairs.none { it.second > 0.0 }) {
            return ChartJsonParseResult.Error("Pie chart has no positive values")
        }
        val finalPairs = if (pairs.size > MAX_PIE_SLICES) {
            val head = pairs.take(MAX_PIE_SLICES - 1)
            val otherTotal = pairs.drop(MAX_PIE_SLICES - 1).sumOf { it.second }
            if (otherTotal > 0.0) head + ("Other" to otherTotal) else head
        } else {
            pairs
        }
        labels = finalPairs.map { it.first }.toMutableList()
        series = mutableListOf(first.copy(values = finalPairs.map { it.second }))
    } else if (typeInfo.type != ChartJsonType.SCATTER) {
        val maxSeriesLen = series.maxOfOrNull { it.values.size } ?: 0
        val maxLen = min(MAX_POINTS, max(labels.size, maxSeriesLen))
        if (maxLen == 0 || series.isEmpty()) {
            return ChartJsonParseResult.Error("Chart has no data series")
        }
        while (labels.size < maxLen) {
            labels.add("#${labels.size + 1}")
        }
        if (labels.size > maxLen) {
            labels = labels.take(maxLen).toMutableList()
        }
        series = series.map { s ->
            if (s.values.size == maxLen) {
                s
            } else {
                val padded = s.values.take(maxLen).toMutableList()
                while (padded.size < maxLen) padded.add(null)
                s.copy(values = padded)
            }
        }.toMutableList()
    }

    val hasAnyValue = if (typeInfo.type == ChartJsonType.SCATTER) {
        series.any { !it.points.isNullOrEmpty() }
    } else {
        series.any { s -> s.values.any { it != null } }
    }
    if (!hasAnyValue) {
        return ChartJsonParseResult.Error("Chart contains no finite numeric values")
    }

    val defaultLegend =
        typeInfo.type == ChartJsonType.PIE || typeInfo.type == ChartJsonType.DONUT || series.size > 1
    val showLegend = explicitLegend ?: defaultLegend

    return ChartJsonParseResult.Ok(
        spec = NormalizedChartSpec(
            type = typeInfo.type,
            orientation = typeInfo.orientation,
            title = title,
            subtitle = subtitle,
            footer = footer,
            unit = unit,
            xLabel = xLabel,
            yLabel = yLabel,
            showValues = showValues,
            showLegend = showLegend,
            labels = labels,
            series = series,
        ),
        repaired = false,
    )
}
