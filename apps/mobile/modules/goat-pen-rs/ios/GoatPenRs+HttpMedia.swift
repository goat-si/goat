import ExpoModulesCore

extension GoatPenRsServiceGroup {
  /// HTTP tunnels and media transfers over Pen (L2-B-wire).
  static let httpMedia = GoatPenRsServiceGroup(id: "httpMedia", jsName: "HttpMedia", rustVersion: 0, events: [])
}

extension GoatPenRsModule {
  /// `GoatPenRs.HttpMedia`: this group's static functions. Raise `rustVersion` when they are complete.
  func httpMediaDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.httpMedia
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
    }
  }
}
