package si.goat.mobile.features.cloudprojects.addproject

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams

/**
 * Builds the `AddProject` route, passing [environmentId] when a machine is selected so
 * [AddProjectSourceScreen] seeds its active machine from the caller instead of falling back to the
 * first connected host (RN: `NewTaskRouteScreen.tsx:322-350`, `AddProjectScreen.tsx:129-170`).
 */
fun addProjectRoute(environmentId: String? = null): GoatRoute.AddProject {
    val id = environmentId?.takeIf { it.isNotBlank() }
    return if (id != null) {
        GoatRoute.AddProject(GoatRouteParams(mapOf(AddProjectRouteKeys.ENVIRONMENT_ID to id)))
    } else {
        GoatRoute.AddProject()
    }
}

/**
 * New task's Add project route (RN NewTaskRouteScreen.tsx:313-325, `sendsSelectedEnvironment`).
 * The machine the task runs on is named when the person chose it, when it can answer, or when no machine is
 * connected; a machine the flow only fell back to is dropped while it cannot answer and another one is connected
 * (#5649), so Add project opens on a connected machine instead.
 */
fun newTaskAddProjectRoute(
    selectedEnvironmentId: String?,
    selectedEnvironmentChosen: Boolean,
    connectedEnvironmentIds: Set<String>,
): GoatRoute.AddProject {
    val sends = selectedEnvironmentId != null && (
        selectedEnvironmentChosen ||
            selectedEnvironmentId in connectedEnvironmentIds ||
            connectedEnvironmentIds.isEmpty()
        )
    return addProjectRoute(selectedEnvironmentId.takeIf { sends })
}

/**
 * Registers all five RN Add Project routes on [GoatDestinationRegistry] (row U7-25):
 * - `AddProject` -> [AddProjectSourceScreen] (`apps/mobile/src/Stack.tsx:840-848`)
 * - `AddProjectRepository` -> [AddProjectRepositoryScreen] (`apps/mobile/src/Stack.tsx:849-853`)
 * - `AddProjectDestination` -> [AddProjectDestinationScreen] (`apps/mobile/src/Stack.tsx:854-858`)
 * - `AddProjectLocal` -> [AddProjectLocalFolderScreen] (`apps/mobile/src/Stack.tsx:859-863`)
 * - `AddProjectNew` -> [AddProjectNewScreen] (`apps/mobile/src/Stack.tsx:864-868`)
 *
 * The integration lead mounts this with one line in `ui/workspace/WorkspaceDestinations.kt`:
 * `registerAddProjectDestinations(coreClient)`
 */
internal fun GoatDestinationRegistry.registerAddProjectDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.AddProject) { route ->
        AddProjectSourceScreen(
            coreClient = coreClient,
            requestedEnvironmentId = (route as GoatRoute.AddProject).params[AddProjectRouteKeys.ENVIRONMENT_ID],
        )
    }
    register(GoatRouteName.AddProjectRepository) { route ->
        AddProjectRepositoryScreen(
            coreClient = coreClient,
            params = (route as GoatRoute.AddProjectRepository).params,
        )
    }
    register(GoatRouteName.AddProjectDestination) { route ->
        AddProjectDestinationScreen(
            coreClient = coreClient,
            params = (route as GoatRoute.AddProjectDestination).params,
        )
    }
    register(GoatRouteName.AddProjectLocal) { route ->
        AddProjectLocalFolderScreen(
            coreClient = coreClient,
            params = (route as GoatRoute.AddProjectLocal).params,
        )
    }
    register(GoatRouteName.AddProjectNew) { route ->
        AddProjectNewScreen(
            coreClient = coreClient,
            params = (route as GoatRoute.AddProjectNew).params,
        )
    }
}
