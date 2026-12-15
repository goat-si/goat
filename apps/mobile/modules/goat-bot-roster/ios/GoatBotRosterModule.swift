import ExpoModulesCore

public class GoatBotRosterModule: Module {
  public func definition() -> ModuleDefinition {
    Name("GoatBotRoster")

    View(GoatBotRosterView.self) {
      Prop("modelJson") { (view: GoatBotRosterView, json: String) in
        view.setModelJson(json)
      }

      Events("onRosterAction", "onFirstPopulatedDisplay", "onUnsupported")
    }
  }
}
