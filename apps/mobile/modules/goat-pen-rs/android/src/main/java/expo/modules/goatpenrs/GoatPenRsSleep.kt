package expo.modules.goatpenrs

import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** Sleeping machine wake and keepalive over Pen (L2-C-wire). */
internal val SLEEP_SERVICE_GROUP = GoatPenRsServiceGroup(id = "sleep", jsName = "Sleep", rustVersion = 0)

/** GoatPenRs.Sleep: this group's static functions. Raise rustVersion when they are complete. */
internal fun GoatPenRsModule.sleepDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(SLEEP_SERVICE_GROUP.jsName) {
    StaticFunction("version") { SLEEP_SERVICE_GROUP.rustVersion }
  }
}
