package expo.modules.goatpenrs

import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** The phone's outbound command queue over Pen (L2-D-wire). It has no Go fallback: off until Rust. */
internal val OUTBOX_SERVICE_GROUP = GoatPenRsServiceGroup(id = "outbox", jsName = "Outbox", rustVersion = 0)

/** GoatPenRs.Outbox: this group's static functions. Raise rustVersion when they are complete. */
internal fun GoatPenRsModule.outboxDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(OUTBOX_SERVICE_GROUP.jsName) {
    StaticFunction("version") { OUTBOX_SERVICE_GROUP.rustVersion }
  }
}
