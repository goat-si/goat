package si.goat.mobile.features.artifacts

import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

private const val PARAM_ENVIRONMENT_ID = "environmentId"
private const val PARAM_MACHINE_LABEL = "machineLabel"
private const val PARAM_ARTIFACT_ID = "artifactId"
private const val PARAM_VERSION = "version"
private const val PARAM_SHOW_ACTIONS = "showActions"

/** Parsed parameters carried by [GoatRoute.ArtifactViewer]. */
data class ArtifactViewerRouteArgs(
    val environmentId: String,
    val machineLabel: String,
    val artifactId: String,
    val version: Int? = null,
    val showActions: Boolean = false,
    /** The machine's own name for headers, null while nothing names it. [machineLabel] then holds words for sentences. */
    val machineName: String? = null,
)

/**
 * Builds the navigation route for [ArtifactViewerScreen], populating the [GoatRouteParams] bag with
 * `environmentId`, `machineLabel`, `artifactId`, optional `version`, and `showActions`.
 */
fun artifactViewerRoute(
    environmentId: String,
    machineLabel: String,
    artifactId: String,
    version: Int? = null,
    showActions: Boolean = false,
): GoatRoute.ArtifactViewer {
    val values = buildMap {
        put(PARAM_ENVIRONMENT_ID, environmentId)
        put(PARAM_MACHINE_LABEL, machineLabel)
        put(PARAM_ARTIFACT_ID, artifactId)
        if (version != null) put(PARAM_VERSION, version.toString())
        put(PARAM_SHOW_ACTIONS, showActions.toString())
    }
    return GoatRoute.ArtifactViewer(GoatRouteParams(values))
}

/** Reverse parser for [artifactViewerRoute]. Returns null if required identifiers are missing. */
fun parseArtifactViewerRoute(route: GoatRoute.ArtifactViewer): ArtifactViewerRouteArgs? {
    val environmentId = route.params[PARAM_ENVIRONMENT_ID]?.trim().orEmpty()
    val artifactId = route.params[PARAM_ARTIFACT_ID]?.trim().orEmpty()
    if (environmentId.isEmpty() || artifactId.isEmpty()) return null
    val machineLabel = route.params[PARAM_MACHINE_LABEL].orEmpty()
    val version = route.params[PARAM_VERSION]?.toIntOrNull()
    val showActions = route.params[PARAM_SHOW_ACTIONS].equals("true", ignoreCase = true)
    return ArtifactViewerRouteArgs(
        environmentId = environmentId,
        machineLabel = machineLabel,
        artifactId = artifactId,
        version = version,
        showActions = showActions,
    )
}
