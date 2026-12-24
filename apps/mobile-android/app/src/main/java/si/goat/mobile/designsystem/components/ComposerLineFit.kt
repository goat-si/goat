package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection

/** More shown characters than one line has on any screen. A longer message is not measured. */
private const val MAX_MEASURED_CHARACTERS = 400

/**
 * Whether a message needs the tall [GoatComposerCapsule]: it has a new line, or its text takes more than the one line of the small
 * capsule. It is measured while composing, at the width the field has there. The capsule then changes in the same frame as the [text] it
 * is asked about, and comes back as soon as the text fits again.
 */
@Stable
internal class ComposerLineFit(private val measurer: TextMeasurer) {
    private data class Line(
        val width: Int, val style: TextStyle, val density: Density, val direction: LayoutDirection, val fonts: FontFamily.Resolver,
    )
    private class Answer(val text: String, val shownBy: VisualTransformation, val line: Line, val severalLines: Boolean)

    /** The line of the small capsule. Null until the field was drawn there. */
    private var line by mutableStateOf<Line?>(null)

    /** The width of the field in the tall capsule, while it is drawn there. */
    private var tallWidth: Int? = null

    /** The last answer. The field, the draft and a moved caret ask about the same text. */
    private var last: Answer? = null

    /** [shownBy] is the field's own transformation: a mention is stored as a link and shown as a short label. */
    fun needsSeveralLines(text: String, shownBy: VisualTransformation): Boolean {
        if ('\n' in text) return true
        val line = line
        if (text.isEmpty() || line == null) return false
        last?.let { if (it.text == text && it.shownBy == shownBy && it.line == line) return it.severalLines }
        return takesSeveralLines(shownBy.filter(AnnotatedString(text)).text, line).also { last = Answer(text, shownBy, line, it) }
    }

    private fun takesSeveralLines(shown: AnnotatedString, line: Line): Boolean = shown.length > MAX_MEASURED_CHARACTERS || measurer.measure(
        text = shown, style = line.style, constraints = Constraints(maxWidth = line.width),
        layoutDirection = line.direction, density = line.density, fontFamilyResolver = line.fonts,
    ).lineCount > 1

    /**
     * The field reports each layout here. The small capsule says how wide its line is. The tall one only says how much wider or narrower
     * the composer became, as when the list beside a thread hides, and which font size there is now. A button that comes or goes beside
     * the tall one counts from the next small layout.
     */
    fun onTextLayout(layout: TextLayoutResult, expanded: Boolean) {
        val input = layout.layoutInput
        val width = input.constraints.maxWidth
        val known = if (expanded) line?.let { it.width + width - (tallWidth ?: width) } else width
        tallWidth = if (expanded) width else null
        if (known != null) line = Line(known.coerceAtLeast(0), input.style, input.density, input.layoutDirection, input.fontFamilyResolver)
    }
}

/** It outlives the message being written: the next one is measured on the same line. */
@Composable
internal fun rememberComposerLineFit(): ComposerLineFit {
    val measurer = rememberTextMeasurer()
    return remember { ComposerLineFit(measurer) }
}
