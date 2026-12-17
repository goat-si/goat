import ExpoModulesCore

extension GoatPenRsServiceGroup {
  /// Sleeping machine wake and keepalive over Pen (L2-C-wire).
  static let sleep = GoatPenRsServiceGroup(id: "sleep", jsName: "Sleep", rustVersion: 0, events: [])
}

extension GoatPenRsModule {
  /// `GoatPenRs.Sleep`: this group's static functions. Raise `rustVersion` when they are complete.
  func sleepDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.sleep
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
    }
  }
}
