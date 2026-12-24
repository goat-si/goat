package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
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
 * capsule. It is measured while composing, at the width the field had there, so the capsule changes in the same frame as the text and
 * comes back as soon as the text fits again.
 */
@Stable
internal class ComposerLineFit(private val measurer: TextMeasurer) {
    private data class Line(
        val width: Int, val style: TextStyle, val density: Density, val direction: LayoutDirection, val fonts: FontFamily.Resolver,
    )

    /** The line of the small capsule. Null until the field was drawn there. */
    private var line by mutableStateOf<Line?>(null)

    /** [shownBy] is the field's own transformation: a mention is stored as a link and shown as a short label. */
    fun needsSeveralLines(text: String, shownBy: VisualTransformation): Boolean {
        if ('\n' in text) return true
        val line = line
        if (text.isEmpty() || line == null) return false
        val shown = shownBy.filter(AnnotatedString(text)).text
        if (shown.length > MAX_MEASURED_CHARACTERS) return true
        return measurer.measure(
            text = shown, style = line.style, constraints = Constraints(maxWidth = line.width),
            layoutDirection = line.direction, density = line.density, fontFamilyResolver = line.fonts,
        ).lineCount > 1
    }

    /** The field reports each layout here. Only the ones in the small capsule count. */
    fun onTextLayout(layout: TextLayoutResult, expanded: Boolean) {
        if (expanded) return
        val input = layout.layoutInput
        line = Line(input.constraints.maxWidth, input.style, input.density, input.layoutDirection, input.fontFamilyResolver)
    }
}

/** One for each message being written ([key]). A turned phone or another font size measures the line again. */
@Composable
internal fun rememberComposerLineFit(key: Any?): ComposerLineFit {
    val measurer = rememberTextMeasurer()
    return remember(key, LocalConfiguration.current.screenWidthDp, LocalDensity.current, measurer) { ComposerLineFit(measurer) }
}
