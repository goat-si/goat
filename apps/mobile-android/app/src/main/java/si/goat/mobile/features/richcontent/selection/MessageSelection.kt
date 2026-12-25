package si.goat.mobile.features.richcontent.selection

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.R

/** Puts selected words into the composer as a quote. Null where nothing can be quoted, and then the toolbar does not offer it. */
internal val LocalMessageQuote = compositionLocalOf<((String) -> Unit)?> { null }

/**
 * Whether the words of a message have the focus, which they take when somebody selects them. A selection ends with its focus, so what
 * clears the focus to close the keyboard asks here first: the composer does not have it then.
 */
internal object MessageSelectionFocus {
    private var holder: Any? = null

    val isHeld: Boolean get() = holder != null

    fun changed(container: Any, hasFocus: Boolean) {
        if (hasFocus) holder = container else if (holder === container) holder = null
    }
}

/**
 * Text that a long press selects in place, with the system's handles. The floating toolbar has Copy, Quote reply (with
 * [LocalMessageQuote], unless [canQuote] is false), Select all and Share. They take the words as they are read, see [selectedWords].
 */
@Composable
internal fun MessageSelectionContainer(modifier: Modifier = Modifier, canQuote: Boolean = true, content: @Composable () -> Unit) {
    val systemClipboard = LocalClipboardManager.current
    val systemToolbar = LocalTextToolbar.current
    val view = LocalView.current
    val quote = LocalMessageQuote.current.takeIf { canQuote }
    val labels = MessageToolbarLabels(quote = stringResource(R.string.b33_quote_reply), share = stringResource(R.string.action_share))
    val clipboard = remember(systemClipboard) { SelectionClipboard(systemClipboard) }
    val toolbar = remember(view, clipboard) { MessageTextToolbar(view, clipboard) }
    SideEffect {
        toolbar.labels = labels
        toolbar.onQuote = quote
    }
    DisposableEffect(toolbar) { onDispose { MessageSelectionFocus.changed(toolbar, false) } }
    CompositionLocalProvider(LocalClipboardManager provides clipboard, LocalTextToolbar provides toolbar) {
        SelectionContainer(modifier.onFocusChanged { MessageSelectionFocus.changed(toolbar, it.isFocused) }) {
            // Copy buttons and text fields inside a message are not part of its selection.
            CompositionLocalProvider(LocalClipboardManager provides systemClipboard, LocalTextToolbar provides systemToolbar, content = content)
        }
    }
}

/** Where a selection copies to. The words are cleaned first, and Quote reply and Share take them without touching the real clipboard. */
internal class SelectionClipboard(private val system: ClipboardManager) : ClipboardManager by system {
    private var taker: ((String) -> Unit)? = null

    override fun setText(annotatedString: AnnotatedString) {
        val words = selectedWords(annotatedString)
        taker?.invoke(words) ?: system.setText(AnnotatedString(words))
    }

    /** The words that [copy] would put on the clipboard. */
    fun take(copy: () -> Unit): String? {
        var words: String? = null
        taker = { words = it }
        try {
            copy()
        } finally {
            taker = null
        }
        return words?.takeIf(String::isNotBlank)
    }
}

/**
 * Tells a tap on a link from a long press on it. Compose opens a link whenever the finger lifts, and after a long press the finger has
 * selected its words.
 */
internal class LinkPress {
    var wasHeld = false
        private set

    fun changed(isHeld: Boolean) { wasHeld = isHeld }
}

internal fun Modifier.watchLinkPress(press: LinkPress): Modifier = pointerInput(press) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        while (true) {
            val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id } ?: break
            if (change.pressed) continue
            press.changed(change.uptimeMillis - down.uptimeMillis >= viewConfiguration.longPressTimeoutMillis)
            // The link answers in the main pass of this event. TalkBack opens a link without any touch, so nothing stays behind.
            awaitPointerEvent(PointerEventPass.Final)
            press.changed(false)
            break
        }
    }
}
