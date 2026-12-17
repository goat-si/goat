import ExpoModulesCore

extension GoatPenRsServiceGroup {
  /// Pairing and account admission over Pen (L2-A-wire).
  static let pairing = GoatPenRsServiceGroup(id: "pairing", jsName: "Pairing", rustVersion: 0, events: [])
}

extension GoatPenRsModule {
  /// `GoatPenRs.Pairing`: this group's static functions. Raise `rustVersion` when they are complete.
  func pairingDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.pairing
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
    }
  }
}
