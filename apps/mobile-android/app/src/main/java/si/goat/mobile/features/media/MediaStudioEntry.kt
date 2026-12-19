package si.goat.mobile.features.media

/**
 * Media Studio opens for an environment the phone knows: paired, or the one it is connected to. Otherwise RN shows
 * "Connect a host" (MobileMediaStudioScreen.tsx:107-129, pass-7 N8-303).
 */
fun mediaStudioHostKnown(
    environmentId: String,
    hostIds: List<String>,
    connectedEnvironmentId: String?,
): Boolean = environmentId.isNotBlank() &&
    (environmentId in hostIds || connectedEnvironmentId == environmentId)

/**
 * A reference photo picked on the phone keeps its local URI, which is read on the phone; host media paths come from
 * the host (RN MobileMediaPromptCapsule.tsx:44-57,76-87, pass-7 N8-302).
 */
fun isDeviceMediaUri(path: String): Boolean {
    val scheme = path.substringBefore(':', missingDelimiterValue = "").lowercase()
    return scheme == "content" || scheme == "file"
}
