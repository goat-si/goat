import ExpoModulesCore

extension GoatPenRsServiceGroup {
  /// The phone's outbound command queue over Pen (L2-D-wire). It has no Go fallback: off until Rust.
  static let outbox = GoatPenRsServiceGroup(id: "outbox", jsName: "Outbox", rustVersion: 0, events: [])
}

extension GoatPenRsModule {
  /// `GoatPenRs.Outbox`: this group's static functions. Raise `rustVersion` when they are complete.
  func outboxDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.outbox
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
    }
  }
}
