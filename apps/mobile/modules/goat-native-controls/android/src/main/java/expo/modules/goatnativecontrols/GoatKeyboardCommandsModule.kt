package expo.modules.goatnativecontrols

import android.annotation.SuppressLint
import android.content.Context
import android.view.KeyEvent
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.platform.GoatKeyboardCommandsDispatcher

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

/** Thin ExpoView host delegating hardware keyboard command matching to :goat-platform-core. */
@SuppressLint("ViewConstructor")
class GoatKeyboardCommandsView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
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
