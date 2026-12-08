package expo.modules.goatnativecontrols

import android.content.Context
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

const val GOAT_TERMINAL_VIEW_CLASS_NAME = "expo.modules.goatterminal.GoatTerminalView"

class GoatKeyboardCommandsModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatKeyboardCommands")

    View(GoatKeyboardCommandsView::class) {
      Prop("enabledCommands") { view: GoatKeyboardCommandsView, commands: List<String> ->
        view.enabledCommands = commands.toSet()
      }
      Events("onCommand")
    }
  }
}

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
    if (view.javaClass.name == GOAT_TERMINAL_VIEW_CLASS_NAME) return true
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

class GoatKeyboardCommandsView(
  context: Context,
  appContext: AppContext
) : ExpoView(context, appContext) {
  private val onCommand by EventDispatcher()
  var enabledCommands = emptySet<String>()

  override fun dispatchKeyEvent(event: KeyEvent): Boolean =
    GoatKeyboardCommandsDispatcher.dispatch(
      root = this,
      event = event,
      enabledCommands = enabledCommands,
      onCommand = { command -> onCommand(mapOf("command" to command)) },
      superDispatch = { super.dispatchKeyEvent(it) },
    )
}
