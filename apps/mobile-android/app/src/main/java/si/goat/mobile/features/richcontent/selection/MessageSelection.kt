package si.goat.mobile.features.richcontent.selection

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.relocation.BringIntoViewResponder
import androidx.compose.foundation.relocation.bringIntoViewResponder
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.toSize
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.rememberBoundedClipboard

/** Puts selected words into the composer as a quote. Null where nothing can be quoted, and then the toolbar does not offer it. */
internal val LocalMessageQuote = compositionLocalOf<((String) -> Unit)?> { null }

/** Opens the actions of the whole message. Null where the message has a "..." of its own. */
internal val LocalMessageMenu = compositionLocalOf<(() -> Unit)?> { null }

/**
 * Whether the words of a message have the focus, which they take when somebody selects them. A selection ends with its focus, so what
 * clears the focus to close the keyboard asks here first: the composer does not have it then.
 */
internal object MessageSelectionFocus {
    private var holder by mutableStateOf<Any?>(null)

    val isHeld: Boolean get() = holder != null

    fun changed(container: Any, hasFocus: Boolean) {
        if (hasFocus) holder = container else if (holder === container) holder = null
    }
}

/**
 * Compose scrolls to whatever gets the focus, and for selected words that is their whole message. A press on a word of a message that the
 * edge cuts off would so move the words away under the finger. The message asks for the part that is on screen, which moves nothing.
 */
@OptIn(ExperimentalFoundationApi::class)
private class MessageKeepsItsPlace : BringIntoViewResponder {
    var place: LayoutCoordinates? = null

    override fun calculateRectForParent(localRect: Rect): Rect {
        val message = place?.takeIf { it.isAttached } ?: return localRect
        // A text field or a link inside the message still comes into view when it gets the focus.
        if (localRect.size != message.size.toSize()) return localRect
        val onScreen = message.findRootCoordinates().localBoundingBoxOf(message, clipBounds = true)
        return if (onScreen.isEmpty) localRect else onScreen.translate(-message.positionInRoot())
    }

    override suspend fun bringChildIntoView(localRect: () -> Rect?) = Unit
}

/**
 * Text that a long press selects in place, with the system's handles. The floating toolbar has Copy, Quote reply (with
 * [LocalMessageQuote], unless [canQuote] is false), the message's actions (with [LocalMessageMenu]), Select all and Share. Copy, Quote
 * reply and Share take the words as they are read, see [selectedWords].
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun MessageSelectionContainer(modifier: Modifier = Modifier, canQuote: Boolean = true, content: @Composable () -> Unit) {
    val systemClipboard = rememberBoundedClipboard()
    val systemToolbar = LocalTextToolbar.current
    val view = LocalView.current
    val focus = LocalFocusManager.current
    val quote = LocalMessageQuote.current.takeIf { canQuote }?.let { take ->
        // The message gives the focus back, or the feed would scroll to it when the composer grows with the quote.
        { words: String -> focus.clearFocus(); take(words) }
    }
    val menu = LocalMessageMenu.current?.let { open -> { focus.clearFocus(); open() } }
    val labels = MessageToolbarLabels(
        quote = stringResource(R.string.b33_quote_reply), menu = stringResource(R.string.b23t_message_actions), share = stringResource(R.string.action_share),
    )
    val clipboard = remember(systemClipboard) { SelectionClipboard(systemClipboard) }
    val toolbar = remember(view, clipboard) { MessageTextToolbar(view, clipboard) }
    val keepsPlace = remember { MessageKeepsItsPlace() }
    SideEffect {
        toolbar.labels = labels
        toolbar.onQuote = quote
        toolbar.onMenu = menu
    }
    DisposableEffect(toolbar) { onDispose { MessageSelectionFocus.changed(toolbar, false) } }
    CompositionLocalProvider(LocalClipboardManager provides clipboard, LocalTextToolbar provides toolbar) {
        SelectionContainer(
            modifier.onFocusChanged { MessageSelectionFocus.changed(toolbar, it.isFocused) }.onPlaced { keepsPlace.place = it }.bringIntoViewResponder(keepsPlace),
        ) {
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
