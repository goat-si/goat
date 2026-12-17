package expo.modules.goatpenrs

import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** HTTP tunnels and media transfers over Pen (L2-B-wire). */
internal val HTTP_MEDIA_SERVICE_GROUP = GoatPenRsServiceGroup(id = "httpMedia", jsName = "HttpMedia", rustVersion = 0)

/** GoatPenRs.HttpMedia: this group's static functions. Raise rustVersion when they are complete. */
internal fun GoatPenRsModule.httpMediaDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(HTTP_MEDIA_SERVICE_GROUP.jsName) {
    StaticFunction("version") { HTTP_MEDIA_SERVICE_GROUP.rustVersion }
  }
}
