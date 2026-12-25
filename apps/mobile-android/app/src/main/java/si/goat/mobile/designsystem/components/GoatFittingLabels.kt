package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp

/**
 * [style] as it is while the longest of [labels] fits on one line of [width], and smaller for all of them when it does not.
 * For short names that stand side by side in slots of one width, so the largest text size cannot cut them off.
 */
@Composable
internal fun fittingLabelStyle(labels: List<String>, style: TextStyle, width: Dp): TextStyle {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    return remember(labels, style, width, density, measurer) {
        val available = with(density) { width.toPx() }
        val widest = labels.maxOfOrNull { measurer.measure(it, style, maxLines = 1, softWrap = false).size.width } ?: 0
        if (widest <= available || available <= 0f) {
            style
        } else {
            // Glyphs are laid out on whole pixels, so a little less than the exact share.
            val share = available / widest * 0.97f
            style.copy(fontSize = style.fontSize * share, lineHeight = style.lineHeight * share)
        }
    }
}
