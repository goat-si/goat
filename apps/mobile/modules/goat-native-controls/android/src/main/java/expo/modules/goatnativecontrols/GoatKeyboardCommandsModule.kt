package expo.modules.goatnativecontrols

import android.content.Context
import android.view.KeyEvent
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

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

class GoatKeyboardCommandsView(
  context: Context,
  appContext: AppContext
) : ExpoView(context, appContext) {
  private val onCommand by EventDispatcher()
  var enabledCommands = emptySet<String>()

  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    val command = commandFor(event)?.takeIf { enabledCommands.contains(it) }
    if (command != null) onCommand(mapOf("command" to command))
    return command != null || super.dispatchKeyEvent(event)
  }

  private fun commandFor(event: KeyEvent): String? {
    if (event.action != KeyEvent.ACTION_DOWN || event.repeatCount != 0) {
      return null
    }
    if (!event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed && !event.isShiftPressed) {
      return when (event.keyCode) {
        KeyEvent.KEYCODE_DPAD_DOWN -> "paletteNext"
        KeyEvent.KEYCODE_DPAD_UP -> "palettePrevious"
        KeyEvent.KEYCODE_ESCAPE -> "paletteDismiss"
        else -> null
      }
    }
    if (!event.isCtrlPressed || event.isAltPressed) {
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
      }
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
    }
  }
}
