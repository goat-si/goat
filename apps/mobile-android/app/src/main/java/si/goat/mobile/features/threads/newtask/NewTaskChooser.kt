package si.goat.mobile.features.threads.newtask

import java.util.UUID
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskDefaultMachine
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft

/**
 * Which machines "Choose project" works with (NewTaskRouteScreen.tsx:290-366): the machine a `machine` param
 * names lists only its projects; No project and Folder path start on it, else on the selected or first connected
 * machine; Add project opens on the machine the new thread runs on.
 */
data class ProjectChooserScope(
    val selectedEnvironmentId: String?,
    val choosingOn: NewTaskEnvironment?,
    val startTarget: NewTaskEnvironment?,
    val addProjectEnvironmentId: String?,
) {
    /** RN screenSubtitle: "Projects on {machine}" while choosing on one machine. */
    val subtitle: String? get() = choosingOn?.let { "Projects on ${it.label}" }

    /** The machine a row's checkout prefers. */
    val preferredEnvironmentId: String? get() = choosingOn?.environmentId ?: selectedEnvironmentId

    /** RN listScopes: only scopes with a project on the machine being chosen. */
    fun pickable(scopes: List<List<NewTaskProject>>): List<List<NewTaskProject>> =
        if (choosingOn == null) scopes else scopes.filter { scope -> scope.any { it.environmentId == choosingOn.environmentId } }
}

fun projectChooserScope(catalog: NewTaskCatalog, route: GoatRoute.NewTaskProject, draftBelow: GoatThreadDraft?): ProjectChooserScope {
    val connected = catalog.connectedEnvironments
    // RN InitialProjectPicker: New thread with no draft underneath starts on the computer's default machine. One that
    // is not available selects nothing: the screen names it, and every row says where it starts.
    val initialMachine = if (!route.defaultMachine) null else when (val default = catalog.defaultMachine) {
        is NewTaskDefaultMachine.Ready -> default.environmentId
        is NewTaskDefaultMachine.Unavailable -> null
        NewTaskDefaultMachine.Unknown -> catalog.fallbackEnvironment?.environmentId
    }
    val selected = initialMachine ?: draftBelow?.environmentId
    val chosen = initialMachine != null || draftBelow != null
    val choosingOn = route.params["machine"]?.let(catalog::environment)
    // RN sendsSelectedEnvironment (#5649): a machine only fallen back to is not named while it cannot answer.
    val cannotAnswer = selected != null && catalog.environment(selected)?.phase?.canAnswer() == false
    val sends = selected != null && (chosen || !cannotAnswer || connected.isEmpty())
    return ProjectChooserScope(
        selectedEnvironmentId = selected,
        choosingOn = choosingOn,
        startTarget = choosingOn ?: connected.firstOrNull { it.environmentId == selected } ?: catalog.fallbackEnvironment,
        addProjectEnvironmentId = choosingOn?.environmentId ?: selected.takeIf { sends },
    )
}

/** RN addProject's fleetLabel (NewTaskRouteScreen.tsx:338): the draft's fleet machine, else the fleet machine being chosen on. */
fun newTaskAddProjectFleetLabel(catalog: NewTaskCatalog, chooser: ProjectChooserScope, draftEnvironmentId: String?): String? =
    catalog.environment(draftEnvironmentId)?.takeIf { it.fleet != null }?.label
        ?: chooser.choosingOn?.takeIf { it.fleet != null }?.label

/**
 * The draft a chosen project opens (RN selectProject, NewTaskRouteScreen.tsx:432-470): with a `draftId` the saved
 * draft takes the project over and keeps its text (RN retargetSavedNewTaskDraft); a draft that is gone gives way to
 * a new one.
 */
fun chosenProjectDraft(route: GoatRoute.NewTaskProject, store: NewTaskFlowStore, project: NewTaskProject): GoatThreadDraft {
    val saved = route.params["draftId"]?.takeIf { it in store.all.value }
    if (saved != null) store.resetWorkspace(saved)
    return GoatThreadDraft(
        requestId = saved ?: UUID.randomUUID().toString(),
        environmentId = project.environmentId,
        projectId = project.id,
        defaultMachine = false,
    )
}
