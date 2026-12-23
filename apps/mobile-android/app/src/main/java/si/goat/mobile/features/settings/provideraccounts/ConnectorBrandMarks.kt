package si.goat.mobile.features.settings.provideraccounts

import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser

/**
 * GOAT's own drawings for the apps in the catalog, on a 24 unit grid with the 1.75 unit stroke of the other GOAT icons. They hint at
 * each app with one plain shape and copy nobody's artwork. [quiet] parts are drawn in a lighter tone of the same ink.
 */
internal enum class ConnectorMark(val strokes: String = "", val fills: String = "", val quiet: String = "") {
    GMAIL(strokes = "M3.5 18.5V7.2L12 13.4L20.5 7.2V18.5", quiet = "M3.5 7.2V6A1.5 1.5 0 0 1 5 4.5H19A1.5 1.5 0 0 1 20.5 6V7.2M3.5 18.5H7M20.5 18.5H17"),
    GOOGLE_CALENDAR(strokes = "M6 5H18A2.5 2.5 0 0 1 20.5 7.5V18A2.5 2.5 0 0 1 18 20.5H6A2.5 2.5 0 0 1 3.5 18V7.5A2.5 2.5 0 0 1 6 5ZM8 3V6.5M16 3V6.5", fills = "M13.5 13.5H17V17H13.5Z", quiet = "M3.5 10H20.5"),
    GOOGLE_DRIVE(strokes = "M9 4H15L21.5 15.5L18.5 20.5H5.5L2.5 15.5Z", quiet = "M9 4L15.5 15.5H21.5M15 4L5.5 20.5M2.5 15.5H15.5"),
    GOOGLE_DOCS(strokes = "M7 3.5H14L19 8.5V18.5A2 2 0 0 1 17 20.5H7A2 2 0 0 1 5 18.5V5.5A2 2 0 0 1 7 3.5ZM14 3.5V8.5H19", quiet = "M8.5 12.2H15.5M8.5 16H13.5"),
    GOOGLE_SHEETS(strokes = "M7 3.5H17A2 2 0 0 1 19 5.5V18.5A2 2 0 0 1 17 20.5H7A2 2 0 0 1 5 18.5V5.5A2 2 0 0 1 7 3.5Z", quiet = "M5 9H19M5 14.5H19M12 9V20.5"),
    GOOGLE_SLIDES(strokes = "M4.5 5H19.5A1.5 1.5 0 0 1 21 6.5V15A1.5 1.5 0 0 1 19.5 16.5H4.5A1.5 1.5 0 0 1 3 15V6.5A1.5 1.5 0 0 1 4.5 5ZM12 16.5V20.5M8.5 20.5H15.5", fills = "M10.3 8L14.8 10.75L10.3 13.5Z"),
    NOTION(strokes = "M5 6.2L16.5 4L19.5 6.5V18.5L8 20.5L5 17.5ZM9.5 16.5V9.5L15 15.5V8.7", quiet = "M5 6.2L8 8.6L19.5 6.5"),
    LINEAR(strokes = "M4 13.5L10.5 20M3.6 9L15 20.4M6 5.8L18.2 18", quiet = "M9.5 3.8A8.6 8.6 0 0 1 20.2 14.5"),
    FIGMA(strokes = "M9 3.5H12V9H9A2.75 2.75 0 0 1 9 3.5ZM12 3.5H15A2.75 2.75 0 0 1 15 9H12ZM9 9H12V14.5H9A2.75 2.75 0 0 1 9 9ZM9 14.5H12V17.25A2.88 2.88 0 1 1 9 14.5Z", fills = "M12.6 11.75A2.4 2.4 0 1 0 17.4 11.75A2.4 2.4 0 1 0 12.6 11.75Z"),
    SENTRY(strokes = "M3.5 18.5L10.7 5.5A1.5 1.5 0 0 1 13.3 5.5L20.5 18.5H16.8A11 11 0 0 0 9.4 8", quiet = "M7.6 11.4A7.4 7.4 0 0 1 12.6 18.5H3.5"),
    SUPABASE(strokes = "M13 3L4.8 13.4H11.6V21L19.2 10.6H13Z"),
    CLOUDFLARE(strokes = "M6.8 17.5H18.2A3.3 3.3 0 0 0 18.6 10.9A6 6 0 0 0 7.2 9.6A4 4 0 0 0 6.8 17.5Z", quiet = "M9 14H15.5"),
    COMPUTER_APPS(strokes = "M5 4.5H19A1.5 1.5 0 0 1 20.5 6V15A1.5 1.5 0 0 1 19 16.5H5A1.5 1.5 0 0 1 3.5 15V6A1.5 1.5 0 0 1 5 4.5ZM8.5 20H15.5", fills = "M8 8H10.6V10.6H8ZM13.4 8H16V10.6H13.4Z", quiet = "M12 16.5V20"),
    PLUG(strokes = "M9 3.5V8M15 3.5V8M6.5 8H17.5V11.5A5.5 5.5 0 0 1 6.5 11.5ZM12 17V20.5"),
    ;

    companion object {
        /** The most exact word first: "google-docs" is a document before it is anything of Google's. */
        private val WORDS = listOf(
            "gmail" to GMAIL, "calendar" to GOOGLE_CALENDAR, "drive" to GOOGLE_DRIVE, "google-docs" to GOOGLE_DOCS, "google docs" to GOOGLE_DOCS,
            "sheets" to GOOGLE_SHEETS, "slides" to GOOGLE_SLIDES, "notion" to NOTION, "linear" to LINEAR, "figma" to FIGMA, "sentry" to SENTRY,
            "supabase" to SUPABASE, "cloudflare" to CLOUDFLARE, "apple-apps" to COMPUTER_APPS, "apple apps" to COMPUTER_APPS,
        )

        /** The drawing for a connector id or name. An app GOAT does not know gets the plug. */
        fun of(brandId: String): ConnectorMark {
            val name = brandId.trim().lowercase()
            return WORDS.firstOrNull { it.first in name }?.second ?: PLUG
        }
    }
}

private const val MARK_GRID = 24f
private const val MARK_STROKE = 1.75f
private const val MARK_QUIET_ALPHA = 0.5f

@Composable
internal fun ConnectorMarkIcon(mark: ConnectorMark, tint: Color, modifier: Modifier = Modifier) {
    val paths = remember(mark) {
        listOf(mark.quiet, mark.strokes, mark.fills).map { data ->
            data.takeIf { it.isNotEmpty() }?.let { PathParser().parsePathString(it).toPath().apply { fillType = PathFillType.NonZero } }
        }
    }
    Canvas(modifier) {
        val stroke = Stroke(MARK_STROKE, cap = StrokeCap.Round, join = StrokeJoin.Round)
        scale(size.minDimension / MARK_GRID, pivot = androidx.compose.ui.geometry.Offset.Zero) {
            paths[0]?.let { drawPath(it, tint.copy(alpha = tint.alpha * MARK_QUIET_ALPHA), style = stroke) }
            paths[1]?.let { drawPath(it, tint, style = stroke) }
            paths[2]?.let { drawPath(it, tint) }
        }
    }
}
