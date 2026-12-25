package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/**
 * [style] as it is while the longest of [labels] fits on one line of [width], and smaller for all of them when it does not.
 * For short names that stand side by side in slots of one width, so the largest text size cannot cut them off. Smaller names
 * keep [shrunkInset] free on each side, for slots with round corners.
 */
@Composable
internal fun fittingLabelStyle(labels: List<String>, style: TextStyle, width: Dp, shrunkInset: Dp = 0.dp): TextStyle {
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    return remember(labels, style, width, shrunkInset, density, measurer) {
        fun widest(tried: TextStyle) = labels.maxOfOrNull { measurer.measure(it, tried, maxLines = 1, softWrap = false).size.width } ?: 0
        val room = with(density) { width.toPx() }
        val shrunkRoom = with(density) { (width - shrunkInset * 2).toPx() }
        if (room <= 0f || shrunkRoom <= 0f || widest(style) <= room) return@remember style
        // The phone enlarges small text more than large text, so one step does not reach the width.
        var fitted = style
        repeat(MAX_STEPS) {
            val now = widest(fitted)
            if (now <= shrunkRoom) return@remember fitted
            val share = (shrunkRoom / now).coerceAtMost(LARGEST_STEP)
            fitted = fitted.copy(
                fontSize = fitted.fontSize * share,
                lineHeight = if (fitted.lineHeight.isSp) fitted.lineHeight * share else fitted.lineHeight,
                letterSpacing = if (fitted.letterSpacing.isSp) fitted.letterSpacing * share else fitted.letterSpacing,
            )
        }
        fitted
    }
}

private const val MAX_STEPS = 12
private const val LARGEST_STEP = 0.98f
