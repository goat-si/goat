package si.goat.mobile.ui.features.library

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.GoatRemoteMachinesSource
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator

/** RN features/workspace/LibraryTabScreen.tsx:258-279,510-524,559-566. */
@Composable
fun LibraryDestination(coreClient: GoatCoreClient, search: LibrarySearchState) {
    val navigator = LocalGoatNavigator.current
    val remoteMachines by ((coreClient as? GoatRemoteMachinesSource)?.remoteMachines
        ?: remember { MutableStateFlow(emptyMap()) }).collectAsStateWithLifecycle()
    LibraryScreen(
        coreClient = coreClient,
        search = search,
        remoteMachines = remoteMachines,
        onOpenPairing = if (navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) {
            {
                val page = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew))
                if (navigator.canOpen(GoatRouteName.Settings)) navigator.openSettings(page) else navigator.navigate(page)
            }
        } else null,
        onOpenProjectFiles = if (navigator.canOpen(GoatRouteName.ProjectFiles)) {
            { project -> navigator.navigate(GoatRoute.ProjectFiles(project.environmentId, project.projectId, project.workspaceRoot, project.projectName)) }
        } else null,
        onOpenArtifact = if (navigator.canOpen(GoatRouteName.ArtifactViewer)) {
            { environment, machine, record, actions -> navigator.navigate(GoatRoute.ArtifactViewer(GoatRouteParams(mapOf(
                "environmentId" to environment, "machineLabel" to machine, "artifactId" to record.id, "showActions" to actions.toString(),
            )))) }
        } else null,
    )
}
