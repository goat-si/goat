package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.projectConnectAppsJson as nativeProjectConnectAppsJson

/** The Connect apps rules of the shared core (goat2-client-core domains/connectors). */
internal object DirectConnectAppsUniFfi {
    fun projectConnectAppsJson(snapshotJson: String, queryJson: String): String = nativeProjectConnectAppsJson(snapshotJson, queryJson)
}
