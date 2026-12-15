package expo.modules.goatbotroster

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

class GoatBotRosterModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatBotRoster")

    View(GoatBotRosterView::class) {
      Prop("modelJson") { view: GoatBotRosterView, json: String -> view.setModelJson(json) }
      Events("onRosterAction", "onFirstPopulatedDisplay", "onUnsupported")
    }
  }
}
