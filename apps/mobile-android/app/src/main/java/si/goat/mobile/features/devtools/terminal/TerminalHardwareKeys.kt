package si.goat.mobile.features.devtools.terminal

import android.view.KeyEvent
import androidx.compose.ui.input.key.Key

private const val ESCAPE = "\u001B"

/**
 * The bytes a hardware key sends to the shell (iOS TerminalHardwareKeyMap). Alt is the terminal's Meta: it puts Escape
 * in front of what the key sends. Null leaves the key to the text field, which types plain text and composes Korean.
 */
internal fun terminalHardwareKeySequence(key: Key, shift: Boolean, ctrl: Boolean, alt: Boolean): String? {
    specialKeySequence(key, shift, ctrl, alt)?.let { return it }
    if (!ctrl && !alt) return null
    val typed = key.typedCharacter(shift) ?: return null
    val base = if (ctrl) controlByte(typed) ?: return null else typed.toString()
    return if (alt) ESCAPE + base else base
}

private fun controlByte(typed: Char): String? = when (typed) {
    ' ' -> TerminalControlSequence.encodeCtrl('@')
    '-' -> TerminalControlSequence.encodeCtrl('_')
    else -> TerminalControlSequence.encodeCtrl(typed)
}

private fun specialKeySequence(key: Key, shift: Boolean, ctrl: Boolean, alt: Boolean): String? = when (key) {
    Key.Enter, Key.NumPadEnter -> if (alt) ESCAPE + "\r" else "\r"
    Key.Escape -> TerminalQuickKey.ESCAPE.sequence
    Key.Tab -> when {
        ctrl || alt -> null
        shift -> TerminalQuickKey.SHIFT_TAB.sequence
        else -> TerminalQuickKey.TAB.sequence
    }
    // Alone, Backspace edits the text field, which passes the change on.
    Key.Backspace -> if (alt) ESCAPE + TerminalLiveInput.DEL else null
    Key.DirectionUp -> cursorKey('A', shift = false, ctrl, alt)
    Key.DirectionDown -> cursorKey('B', shift = false, ctrl, alt)
    Key.DirectionRight -> cursorKey('C', shift = false, ctrl, alt)
    Key.DirectionLeft -> cursorKey('D', shift, ctrl, alt)
    Key.MoveHome -> cursorKey('H', shift = false, ctrl, alt)
    Key.MoveEnd -> cursorKey('F', shift = false, ctrl, alt)
    Key.Delete -> tildeKey(3, ctrl, alt)
    Key.PageUp -> tildeKey(5, ctrl, alt)
    Key.PageDown -> tildeKey(6, ctrl, alt)
    else -> null
}

/** xterm's modifier parameter: 1, plus 1 for Shift, 2 for Alt and 4 for Ctrl. */
private fun modifierParameter(shift: Boolean, ctrl: Boolean, alt: Boolean): Int =
    1 + (if (shift) 1 else 0) + (if (alt) 2 else 0) + (if (ctrl) 4 else 0)

private fun cursorKey(final: Char, shift: Boolean, ctrl: Boolean, alt: Boolean): String {
    val modifier = modifierParameter(shift, ctrl, alt)
    return if (modifier == 1) "$ESCAPE[$final" else "$ESCAPE[1;$modifier$final"
}

private fun tildeKey(number: Int, ctrl: Boolean, alt: Boolean): String {
    val modifier = modifierParameter(shift = false, ctrl, alt)
    return if (modifier == 1) "$ESCAPE[$number~" else "$ESCAPE[$number;$modifier~"
}

/** The character on the key, for chords: the text field never gets to see them. */
private fun Key.typedCharacter(shift: Boolean): Char? {
    val code = (keyCode shr 32).toInt()
    return when (code) {
        in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> (if (shift) 'A' else 'a') + (code - KeyEvent.KEYCODE_A)
        in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> if (shift) SHIFTED_DIGITS[code - KeyEvent.KEYCODE_0] else '0' + (code - KeyEvent.KEYCODE_0)
        else -> SYMBOL_KEYS[code]?.let { (plain, shifted) -> if (shift) shifted else plain }
    }
}

private const val SHIFTED_DIGITS = ")!@#$%^&*("

private val SYMBOL_KEYS = mapOf(
    KeyEvent.KEYCODE_SPACE to (' ' to ' '),
    KeyEvent.KEYCODE_AT to ('@' to '@'),
    KeyEvent.KEYCODE_GRAVE to ('`' to '~'),
    KeyEvent.KEYCODE_MINUS to ('-' to '_'),
    KeyEvent.KEYCODE_EQUALS to ('=' to '+'),
    KeyEvent.KEYCODE_LEFT_BRACKET to ('[' to '{'),
    KeyEvent.KEYCODE_RIGHT_BRACKET to (']' to '}'),
    KeyEvent.KEYCODE_BACKSLASH to ('\\' to '|'),
    KeyEvent.KEYCODE_SEMICOLON to (';' to ':'),
    KeyEvent.KEYCODE_APOSTROPHE to ('\'' to '"'),
    KeyEvent.KEYCODE_COMMA to (',' to '<'),
    KeyEvent.KEYCODE_PERIOD to ('.' to '>'),
    KeyEvent.KEYCODE_SLASH to ('/' to '?'),
)

/** True when Right Alt gives this key another character in the keyboard's layout. */
internal fun KeyEvent.typesLayoutCharacterWithAlt(): Boolean {
    if (metaState and KeyEvent.META_ALT_RIGHT_ON == 0) return false
    val withAlt = getUnicodeChar(metaState)
    return withAlt != 0 && withAlt != getUnicodeChar(metaState and KeyEvent.META_ALT_MASK.inv())
}
