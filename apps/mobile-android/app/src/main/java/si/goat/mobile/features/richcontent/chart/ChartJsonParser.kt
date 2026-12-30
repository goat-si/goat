package si.goat.mobile.features.richcontent.chart

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter

/** Reads a chart in Rust (`rich_parse_chart_json`). In a build without the library a chart shows its source. */
fun parseChartJson(raw: String, streaming: Boolean = false): ChartJsonParseResult =
    RustWave2RichContentAdapter.parseChartJsonOrNull(raw, streaming)
        ?: ChartJsonParseResult.Error("Charts need the Rust library")
