package si.goat.mobile.features.devtools.terminal

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import kotlin.math.abs
import si.goat.mobile.core.ffi.DirectTerminalErgonomicsUniFfi
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Two fingers that scroll never keep exactly the same distance. A pinch starts past this change, as on iOS. */
private const val PINCH_THRESHOLD = 0.08f

/**
 * Two fingers change the terminal's text size. While they move, the drawn terminal is only scaled: a new size resizes the
 * shell that other computers show too, so [onSize] gets one size when the fingers lift.
 */
@Composable
internal fun TerminalPinchBox(sizePt: Double, onSize: (Double) -> Unit, modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    val current by rememberUpdatedState(sizePt)
    val apply by rememberUpdatedState(onSize)
    var pinched by remember { mutableStateOf<Double?>(null) }
    Box(modifier.clipToBounds().pointerInput(Unit) { detectTerminalPinch({ current }, { pinched = it }, { apply(it) }) }) {
        Box(
            Modifier.fillMaxSize().graphicsLayer {
                val scale = ((pinched ?: current) / current).toFloat()
                scaleX = scale
                scaleY = scale
                // The grid grows from its first cell, as the resized terminal will.
                transformOrigin = TransformOrigin(0f, 0f)
            },
            content = content,
        )
        pinched?.let { TerminalPinchSizeLabel(it, Modifier.align(Alignment.Center)) }
    }
}

/**
 * Watches the touches before the terminal gets them and takes them only once they are a pinch, so scrolling, tapping and
 * selecting stay with the terminal. Taking them cancels what the terminal had begun.
 */
private suspend fun PointerInputScope.detectTerminalPinch(size: () -> Double, onPreview: (Double?) -> Unit, onSize: (Double) -> Unit) {
    awaitEachGesture {
        val first = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        var start = 0.0
        var startSpan = 0f
        var pinched: Double? = null
        var cancelled = false
        try {
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Initial)
                // Compose ends a cancelled gesture with an event that is already consumed.
                cancelled = cancelled || event.changes.any { it.isConsumed }
                val fingers = event.changes.filter { it.pressed }
                if (fingers.size == 2 && !cancelled) {
                    val span = (fingers[0].position - fingers[1].position).getDistance()
                    val moved = abs(span - startSpan)
                    when {
                        // One finger that rested before the second came is selecting text.
                        startSpan == 0f -> if (pinched != null || event.changes.maxOf { it.uptimeMillis } - first.uptimeMillis < viewConfiguration.longPressTimeoutMillis) {
                            startSpan = span
                            start = pinched ?: size()
                        }
                        pinched != null || (moved > viewConfiguration.touchSlop && moved > startSpan * PINCH_THRESHOLD) -> {
                            pinched = DirectTerminalErgonomicsUniFfi.pinchFontSize(start, (span / startSpan).toDouble())
                            onPreview(pinched)
                        }
                    }
                }
                // A finger that comes back can land anywhere, so the distance is measured anew.
                if (fingers.size < 2) startSpan = 0f
                if (pinched != null) event.changes.forEach { it.consume() }
                if (fingers.isEmpty()) break
            }
        } finally {
            if (pinched != null) onPreview(null)
        }
        pinched?.takeIf { !cancelled && it != size() }?.let(onSize)
    }
}

/** The size a pinch would lead to. The accessible way to the same setting is the menu with A- and A+. */
@Composable
internal fun TerminalPinchSizeLabel(sizePt: Double, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val number = remember(sizePt) { NumberFormat.getNumberInstance().apply { minimumFractionDigits = 1; maximumFractionDigits = 1 }.format(sizePt) }
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.heightIn(min = 36.dp).clearAndSetSemantics { },
    ) {
        Box(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text("$number pt", style = GoatTokens.TabularNumericStyle, color = colors.foreground, maxLines = 1)
        }
    }
}
