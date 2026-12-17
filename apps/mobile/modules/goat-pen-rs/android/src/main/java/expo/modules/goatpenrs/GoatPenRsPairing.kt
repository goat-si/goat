package expo.modules.goatpenrs

import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** Pairing and account admission over Pen (L2-A-wire). */
internal val PAIRING_SERVICE_GROUP = GoatPenRsServiceGroup(id = "pairing", jsName = "Pairing", rustVersion = 0)

/** GoatPenRs.Pairing: this group's static functions. Raise rustVersion when they are complete. */
internal fun GoatPenRsModule.pairingDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(PAIRING_SERVICE_GROUP.jsName) {
    StaticFunction("version") { PAIRING_SERVICE_GROUP.rustVersion }
  }
}
