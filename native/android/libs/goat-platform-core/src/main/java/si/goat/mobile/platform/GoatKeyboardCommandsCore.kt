package si.goat.mobile.platform

import android.content.Context
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout

const val GOAT_TERMINAL_VIEW_CLASS_NAME = "expo.modules.goatterminal.GoatTerminalView"
const val GOAT_TERMINAL_CORE_VIEW_CLASS_NAME = "si.goat.mobile.terminal.GoatTerminalCoreView"

object GoatKeyboardCommandsDispatcher {
  fun isFocusedInTerminal(root: ViewGroup): Boolean {
    var current: View? = root.findFocus()
    while (current != null && current !== root) {
      if (isTerminalView(current)) return true
      current = current.parent as? View
    }
    return false
  }

  private fun isTerminalView(view: View): Boolean {
    val name = view.javaClass.name
    if (name == GOAT_TERMINAL_VIEW_CLASS_NAME || name == GOAT_TERMINAL_CORE_VIEW_CLASS_NAME) return true
    val description = view.contentDescription?.toString()
    return description != null && description.startsWith("goat-terminal-")
  }

  fun commandFor(event: KeyEvent, enabledCommands: Set<String>): String? {
    if (event.action != KeyEvent.ACTION_DOWN || event.repeatCount != 0) {
      return null
    }
    if (!event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed && !event.isShiftPressed) {
      return when (event.keyCode) {
        KeyEvent.KEYCODE_DPAD_DOWN -> "paletteNext"
        KeyEvent.KEYCODE_DPAD_UP -> "palettePrevious"
        KeyEvent.KEYCODE_ESCAPE -> "paletteDismiss"
        else -> null
      }?.takeIf { enabledCommands.contains(it) }
    }
    if (!event.isCtrlPressed || event.isAltPressed || event.isMetaPressed) {
      return null
    }
    if (event.isShiftPressed) {
      return when (event.keyCode) {
        KeyEvent.KEYCODE_C -> "copyThreadReference"
        KeyEvent.KEYCODE_F -> "files"
        KeyEvent.KEYCODE_H -> "cycleHost"
        KeyEvent.KEYCODE_R -> "review"
        KeyEvent.KEYCODE_T -> "terminal"
        else -> null
      }?.takeIf { enabledCommands.contains(it) }
    }
    return when (event.keyCode) {
      KeyEvent.KEYCODE_N -> "newTask"
      KeyEvent.KEYCODE_F -> "focusSearch"
      KeyEvent.KEYCODE_K -> if (enabledCommands.contains("commandPalette")) "commandPalette" else "focusSearch"
      KeyEvent.KEYCODE_LEFT_BRACKET -> "back"
      KeyEvent.KEYCODE_BACKSLASH -> "toggleSidebar"
      in KeyEvent.KEYCODE_1..KeyEvent.KEYCODE_9 ->
        "thread.jump.${event.keyCode - KeyEvent.KEYCODE_1 + 1}"
      else -> null
    }?.takeIf { enabledCommands.contains(it) }
  }

  fun dispatch(
    root: ViewGroup,
    event: KeyEvent,
    enabledCommands: Set<String>,
    onCommand: (String) -> Unit,
    superDispatch: (KeyEvent) -> Boolean,
  ): Boolean {
    // When a terminal has focus, dispatch directly to the focused child so Ctrl+K, Ctrl+N,
    // Ctrl+[, Ctrl+\, Escape, and arrow keys reach the shell instead of triggering app shortcuts.
    if (isFocusedInTerminal(root)) {
      return superDispatch(event)
    }
    val command = commandFor(event, enabledCommands)
    if (command != null) onCommand(command)
    return command != null || superDispatch(event)
  }
}

open class GoatKeyboardCommandsCoreView(context: Context) : FrameLayout(context) {
  var enabledCommands: Set<String> = emptySet()
  var onCommand: ((String) -> Unit)? = null

  override fun dispatchKeyEvent(event: KeyEvent): Boolean =
    GoatKeyboardCommandsDispatcher.dispatch(
      root = this,
      event = event,
      enabledCommands = enabledCommands,
      onCommand = { command -> onCommand?.invoke(command) },
      superDispatch = { super.dispatchKeyEvent(it) },
    )
}
