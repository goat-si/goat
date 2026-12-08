package expo.modules.goatterminal

import android.view.KeyEvent
import android.view.View

internal fun createTerminalHardwareKeyListener(
  isReadOnly: () -> Boolean,
  onSequence: (String) -> Unit,
): View.OnKeyListener = View.OnKeyListener { _, keyCode, event ->
  if (isReadOnly()) return@OnKeyListener true
  val sequence = TerminalHardwareKeyEncoder.sequence(keyCode, event) ?: return@OnKeyListener false
  onSequence(sequence)
  true
}

/**
 * Maps Android hardware key events to VT/xterm escape sequences matching iOS
 * `TerminalHardwareKeyEncoder` in `GoatTerminalView.swift`.
 */
internal object TerminalHardwareKeyEncoder {
  fun sequence(keyCode: Int, event: KeyEvent): String? {
    if (event.action != KeyEvent.ACTION_DOWN) return null

    if (event.isCtrlPressed && !event.isAltPressed) {
      return when (keyCode) {
        in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z ->
          (keyCode - KeyEvent.KEYCODE_A + 1).toChar().toString()
        KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_AT -> "\u0000"
        KeyEvent.KEYCODE_LEFT_BRACKET -> "\u001B"
        KeyEvent.KEYCODE_BACKSLASH -> "\u001C"
        KeyEvent.KEYCODE_RIGHT_BRACKET -> "\u001D"
        KeyEvent.KEYCODE_6 -> if (event.isShiftPressed) "\u001E" else null
        KeyEvent.KEYCODE_MINUS -> "\u001F"
        KeyEvent.KEYCODE_SLASH -> if (event.isShiftPressed) "\u007F" else null
        else -> null
      }
    }

    return when (keyCode) {
      KeyEvent.KEYCODE_DEL -> "\u007F"
      KeyEvent.KEYCODE_FORWARD_DEL -> "\u001B[3~"
      KeyEvent.KEYCODE_ESCAPE -> "\u001B"
      KeyEvent.KEYCODE_TAB -> if (event.isShiftPressed) "\u001B[Z" else "\t"
      KeyEvent.KEYCODE_DPAD_UP -> "\u001B[A"
      KeyEvent.KEYCODE_DPAD_DOWN -> "\u001B[B"
      KeyEvent.KEYCODE_DPAD_RIGHT -> "\u001B[C"
      KeyEvent.KEYCODE_DPAD_LEFT -> "\u001B[D"
      KeyEvent.KEYCODE_MOVE_HOME -> "\u001B[H"
      KeyEvent.KEYCODE_MOVE_END -> "\u001B[F"
      KeyEvent.KEYCODE_PAGE_UP -> "\u001B[5~"
      KeyEvent.KEYCODE_PAGE_DOWN -> "\u001B[6~"
      else -> null
    }
  }
}
