package si.goat.mobile.designsystem.theme

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import org.json.JSONObject
import si.goat.mobile.features.richcontent.marks.InlineMark

/**
 * How marks are drawn: the `marks` tokens of the computer's theme (iOS GoatMarkTheme.swift). [None] is a theme without them,
 * and marks then read as plain text.
 */
@Immutable
data class GoatMarkTheme(
    val shape: Shape = Shape.HIGHLIGHTER,
    val intensity: Intensity = Intensity.LOW,
    val ranks: Map<Int, Color> = emptyMap(),
    val tones: Map<InlineMark.Tone, Color> = emptyMap(),
) {
    enum class Shape { HIGHLIGHTER, PLATE, BAND, UNDERLINE, PILL, NONE }

    /** How many ranks are drawn. The others read as plain text. */
    enum class Intensity(val lastRank: Int) { OFF(0), LOW(1), MEDIUM(2), HIGH(3) }

    /** One mark as drawn on a palette: rank 1 in the theme's shape, the ranks below it as lines, so they never outshine it. */
    @Immutable
    data class Look(val shape: Shape, val color: Color, val ink: Color?, val lineWidthDp: Int, val isBold: Boolean)

    /** Null when the mark reads as plain text. */
    fun look(mark: InlineMark, colors: GoatColorTokens): Look? {
        if (shape == Shape.NONE || mark.rank > intensity.lastRank) return null
        val stock = stockColor(mark.tone, colors.isDark)
        // A tone says more than a rank, so its color wins over the color of the rank.
        val wanted = (if (mark.tone == InlineMark.Tone.NEUTRAL) ranks[mark.rank] else null) ?: tones[mark.tone] ?: stock
        val surfaces = listOf(colors.screen, colors.card, colors.groupedCard, colors.navSelectedIndicator)
        if (mark.rank == 1 && shape != Shape.UNDERLINE) {
            val fill = wanted.compositeOver(colors.screen)
            // A mid gray leaves both inks just short of readable. Black is not.
            val ink = listOf(DARK_INK, LIGHT_INK).maxBy { goatContrast(it, fill) }.takeIf { goatContrast(it, fill) >= MIN_INK_CONTRAST } ?: Color.Black
            return Look(shape, fill, ink, lineWidthDp = 0, isBold = true)
        }
        val line = listOf(wanted, stock).map { it.compositeOver(colors.screen) }
            .firstOrNull { color -> surfaces.all { goatContrast(color, it) >= MIN_LINE_CONTRAST } } ?: colors.foreground
        return Look(Shape.UNDERLINE, line, ink = null, lineWidthDp = if (mark.rank == 3) 1 else 2, isBold = mark.rank < 3)
    }

    companion object {
        val None = GoatMarkTheme(shape = Shape.NONE)
        private const val MIN_LINE_CONTRAST = 3f
        private const val MIN_INK_CONTRAST = 4.5f
        private val DARK_INK = Color(0xFF111111)
        private val LIGHT_INK = Color(0xFFFFFFFF)

        internal fun stockColor(tone: InlineMark.Tone, isDark: Boolean): Color = Color(
            when (tone) {
                InlineMark.Tone.NEUTRAL -> if (isDark) 0xFFFBBF24 else 0xFFB45309
                InlineMark.Tone.GOOD -> if (isDark) 0xFF4ADE80 else 0xFF15803D
                InlineMark.Tone.WARN -> if (isDark) 0xFFFB923C else 0xFFC2410C
                InlineMark.Tone.DANGER -> if (isDark) 0xFFF87171 else 0xFFB91C1C
            },
        )

        /**
         * The tokens of an environment theme, with those of the appearance's variant over them. Every value that is missing,
         * unknown or of another type falls back by itself. [None] when the theme has none.
         */
        fun decode(theme: JSONObject?, darkTheme: Boolean, readColor: (String?) -> Color?): GoatMarkTheme {
            val variant = theme?.optJSONObject("variants")?.optJSONObject(if (darkTheme) "dark" else "light")
            val layers = listOfNotNull(theme?.optJSONObject("marks"), variant?.optJSONObject("marks"))
            if (layers.isEmpty()) return None
            return layers.fold(GoatMarkTheme()) { marks, layer ->
                val colors = { key: String ->
                    layer.optJSONObject(key)?.let { map -> map.keys().asSequence().mapNotNull { name -> readColor(map.opt(name) as? String)?.let { name to it } }.toList() }.orEmpty()
                }
                GoatMarkTheme(
                    shape = word<Shape>(layer.opt("shape")) ?: marks.shape,
                    intensity = word<Intensity>(layer.opt("intensity")) ?: marks.intensity,
                    ranks = marks.ranks + colors("ranks").mapNotNull { (name, color) -> name.toIntOrNull()?.takeIf { it in 1..3 }?.let { it to color } },
                    tones = marks.tones + colors("tones").mapNotNull { (name, color) -> InlineMark.Tone.fromName(name)?.let { it to color } },
                )
            }
        }

        private inline fun <reified T : Enum<T>> word(value: Any?): T? =
            (value as? String)?.trim()?.let { name -> enumValues<T>().firstOrNull { it.name.equals(name, ignoreCase = true) } }
    }
}

/** The mark style of the computer the app follows. */
val LocalGoatMarks = staticCompositionLocalOf { GoatMarkTheme.None }
