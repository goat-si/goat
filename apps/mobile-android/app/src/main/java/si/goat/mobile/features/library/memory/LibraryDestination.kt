package si.goat.mobile.features.library.memory

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.pairing.flow.openAddEnvironment
import si.goat.mobile.navigation.LocalGoatNavigator

/** RN features/workspace/LibraryTabScreen.tsx:258-279,510-524,559-566. */
@Composable
fun LibraryDestination(coreClient: GoatCoreClient, search: LibrarySearchState) {
    val navigator = LocalGoatNavigator.current
    var artifactRefreshKey by remember { mutableIntStateOf(0) }
    val libraryVisible = navigator.stack.isEmpty()
    LaunchedEffect(libraryVisible) {
        if (libraryVisible) artifactRefreshKey++
    }
    val remoteMachines by ((coreClient as? GoatRemoteMachinesSource)?.remoteMachines
        ?: remember { MutableStateFlow(emptyMap()) }).collectAsStateWithLifecycle()
    LibraryScreen(
        coreClient = coreClient,
        search = search,
        remoteMachines = remoteMachines,
        artifactRefreshKey = artifactRefreshKey,
        onOpenArtifact = { environmentId, machineLabel, artifactId, showActions ->
            navigator.navigate(artifactViewerRoute(environmentId, machineLabel, artifactId, showActions = showActions))
        },
        onOpenPairing = if (navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)) {
            { navigator.openAddEnvironment() }
        } else null,
        onOpenProjectFiles = if (navigator.canOpen(GoatRouteName.ProjectFiles)) {
            { project -> navigator.navigate(GoatRoute.ProjectFiles(project.environmentId, project.projectId, project.workspaceRoot, project.projectName)) }
        } else null,
    )
}
