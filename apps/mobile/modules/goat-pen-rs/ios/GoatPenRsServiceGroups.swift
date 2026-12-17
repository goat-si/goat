/// One `goat.mobile.pen_services.v1` service group (`apps/mobile/src/lib/penServicesSwitch.ts`) on the GoatPenRs module.
///
/// Each group owns one file, `GoatPenRs+<Group>.swift`: its descriptor and its Expo class `GoatPenRs.<jsName>`, whose
/// static functions are the group's whole JS surface. `version()` tells JS whether this binary has the group's Rust
/// path: JS keeps the group on its fallback (Go, or off for the outbox) unless it is at least
/// `PEN_SERVICE_RUST_VERSION`, so a JS update running on an older binary never reaches a missing function.
struct GoatPenRsServiceGroup: Sendable {
  /// The group id in penServicesSwitch.ts.
  let id: String
  /// The class JS reads: `GoatPenRs.<jsName>`.
  let jsName: String
  /// 0 while this binary has no Rust path for the group.
  let rustVersion: Int
  /// Events the group sends through the module; declared once with the module's own (see `events(core:)`).
  let events: [String]
}

enum GoatPenRsServiceGroups {
  /// Registration order. Each group's class is added by its own line in `GoatPenRsModule.definition()`.
  static let all: [GoatPenRsServiceGroup] = [.pairing, .httpMedia, .sleep, .outbox]

  /// The module's single event list: its own events, then each group's. A name declared twice stops the module.
  static func events(core: [String]) -> [String] {
    let names = core + all.flatMap(\.events)
    var seen = Set<String>()
    for name in names {
      precondition(seen.insert(name).inserted, "GoatPenRs event \(name) is declared twice")
    }
    return names
  }
}
