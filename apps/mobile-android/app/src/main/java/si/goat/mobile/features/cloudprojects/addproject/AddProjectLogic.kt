package si.goat.mobile.features.cloudprojects.addproject

import si.goat.mobile.core.AddProjectBrowseOutcome
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Pure screen state, environment resolution, chooser draft handoff, and new-folder validation
 * logic for Add Project.
 *
 * RN truth:
 * - apps/mobile/src/features/projects/AddProjectScreen.logic.ts:1-74
 * - apps/mobile/src/features/projects/AddProjectScreen.tsx:168-191,285-288,1051
 * - apps/mobile/src/features/projects/use-browse-new-folder.tsx:43-47
 * - apps/mobile/src/lib/newFolder.ts:1-80
 * - apps/mobile/src/features/connection/useConnectHubEntryLabel.ts:9-17
 * - packages/client-runtime/src/connection/presentation.ts:193-225
 * - packages/goat2-client/src/shared/connectionPhase.ts:13-24
 */

/** RN: packages/goat2-client/src/shared/connectionPhase.ts:13-17. */
fun canCreateProjectInEnvironment(phase: NewTaskConnectionPhase?): Boolean =
    phase == NewTaskConnectionPhase.CONNECTED

/** RN: packages/goat2-client/src/shared/connectionPhase.ts:20-24. */
fun canPreloadBrowsePath(phase: NewTaskConnectionPhase?): Boolean =
    phase == NewTaskConnectionPhase.CONNECTED

/** RN: apps/mobile/src/features/projects/AddProjectScreen.logic.ts:12-22. */
fun isMissingCloneParentBrowseFailure(
    cloning: Boolean,
    failure: AddProjectBrowseOutcome.Failure?,
): Boolean = cloning && failure != null && failure.pathMissing

/** RN: apps/mobile/src/features/projects/AddProjectScreen.logic.ts:24-45. */
fun resolveAddProjectEnvironment(
    environmentOptions: List<AddProjectEnvironmentOption>,
    requestedEnvironmentId: String?,
): AddProjectEnvironmentOption? {
    if (requestedEnvironmentId != null) {
        return environmentOptions.firstOrNull {
            it.environmentId == requestedEnvironmentId && canCreateProjectInEnvironment(it.connectionPhase)
        }
    }
    return environmentOptions.firstOrNull { canCreateProjectInEnvironment(it.connectionPhase) }
}

/** RN: apps/mobile/src/features/projects/AddProjectScreen.logic.ts:60-74. */
fun chooserDraftKey(
    stack: List<GoatStackEntry>,
    readFlowDraftKey: (flowKey: String) -> String?,
): String? {
    val chooserIndex = stack.indexOfLast { !it.route.name.rnName.startsWith("AddProject") }
    if (chooserIndex < 0) return null
    val chooser = stack[chooserIndex].route
    if (chooser !is GoatRoute.NewTaskProject) return null
    val savedDraftId = chooser.params["draftId"]
    if (savedDraftId != null) return savedDraftId
    val draftRoute = stack.getOrNull(chooserIndex - 1)?.route as? GoatRoute.Thread ?: return null
    val draft = (draftRoute.target as? GoatThreadTarget.Draft)?.draft ?: return null
    return readFlowDraftKey(draft.requestId) ?: draft.extras["draftId"]
}

/** RN: packages/client-runtime/src/connection/presentation.ts:193-225. */
fun addProjectConnectionStatusText(
    phase: NewTaskConnectionPhase,
    error: String?,
    unreachable: Boolean = false,
): String = when (phase) {
    NewTaskConnectionPhase.AVAILABLE -> "Available"
    NewTaskConnectionPhase.OFFLINE -> "Offline"
    NewTaskConnectionPhase.CONNECTING -> "Connecting..."
    NewTaskConnectionPhase.RECONNECTING -> when {
        unreachable && !error.isNullOrBlank() -> "Host unreachable. Reconnecting... Reason: $error"
        unreachable -> "Host unreachable. Reconnecting..."
        !error.isNullOrBlank() -> "Failed to connect. Reconnecting... Reason: $error"
        else -> "Reconnecting..."
    }
    NewTaskConnectionPhase.CONNECTED -> "Connected"
    NewTaskConnectionPhase.UNSUPPORTED -> "Client not supported"
    NewTaskConnectionPhase.ERROR -> if (!error.isNullOrBlank()) {
        "Connection failed. Reason: $error"
    } else {
        "Connection failed"
    }
}

/** RN: apps/mobile/src/features/connection/useConnectHubEntryLabel.ts:9-17. */
fun connectHubEntryLabel(environments: List<AddProjectEnvironmentOption>): String {
    val localEnvironments = environments.filter { !it.isRelayManaged }
    return if (localEnvironments.isEmpty()) "Connect hub" else "Change hub"
}

/** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:285-288,1051. */
fun AddProjectEnvironmentOption.effectiveCanCloneProject(): Boolean =
    canCreateProjectInEnvironment(connectionPhase) &&
        !isGoat2Pen &&
        canCloneProject &&
        canWriteSourceControl &&
        canCreateProject

/**
 * Manages requested vs manual environment selection on AddProjectSourceScreen.
 * RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:168-191.
 */
class AddProjectSourceEnvironmentSelector {
    private var previousRequest: String? = null
    private var initialized: Boolean = false
    var selectedEnvironmentId: String? = null
        private set

    fun syncRequestedEnvironment(requestedEnvironmentId: String?) {
        if (!initialized || previousRequest != requestedEnvironmentId) {
            initialized = true
            previousRequest = requestedEnvironmentId
            selectedEnvironmentId = requestedEnvironmentId
        }
    }

    fun selectManual(environmentId: String) {
        selectedEnvironmentId = environmentId
    }

    fun filterAndSort(options: List<AddProjectEnvironmentOption>): List<AddProjectEnvironmentOption> =
        options
            .filter {
                canCreateProjectInEnvironment(it.connectionPhase) ||
                    it.environmentId == selectedEnvironmentId
            }
            .sortedBy { it.label }

    fun resolve(options: List<AddProjectEnvironmentOption>): AddProjectEnvironmentOption? {
        val visible = filterAndSort(options)
        return visible.firstOrNull { it.environmentId == selectedEnvironmentId }
            ?: visible.firstOrNull { canCreateProjectInEnvironment(it.connectionPhase) }
    }
}

// --- New folder validation & refusal mapping (apps/mobile/src/lib/newFolder.ts & use-browse-new-folder.tsx) ---

/** RN: apps/mobile/src/features/projects/use-browse-new-folder.tsx:43-47. */
fun initialNewFolderName(
    typedName: String,
    existingNames: List<String>,
    caseInsensitive: Boolean,
): String {
    val typed = typedName.trim()
    if (typed.isEmpty()) return ""
    val taken = existingNames.any { existing ->
        if (caseInsensitive) existing.equals(typed, ignoreCase = true) else existing == typed
    }
    return if (taken) "" else typed
}

/** RN: apps/mobile/src/lib/newFolder.ts:5-43. */
fun newFolderErrorMessage(reason: String?, message: String? = null): String = when (reason) {
    "already_exists" -> "A file or folder with this name already exists."
    "invalid_name" -> "Use a plain folder name: no \u201C..\u201D, control characters or reserved names."
    "workspace_path_outside_root",
    "resolved_path_outside_root",
    -> "The folder has to stay inside this workspace."
    "permission_denied" -> "Permission denied creating the folder."
    "parent_missing" -> "The parent folder no longer exists."
    "protected_location" -> "Folders cannot be created in this location."
    "not_connected" -> "The environment is not connected."
    "unsupported",
    "bad_frame",
    "unknown_frame",
    "not_authorized",
    -> "This connection cannot make folders."
    "create_directory_failed" -> "The folder could not be created."
    else -> {
        val trimmed = if (reason != null) message?.trim().orEmpty() else ""
        trimmed.ifEmpty { "The folder could not be created." }
    }
}

/** RN: apps/mobile/src/lib/newFolder.ts:50-60. */
fun newFolderNameProblem(name: String, nested: Boolean): String? {
    val trimmed = name.trim()
    if (trimmed.isEmpty()) return null
    val invalid = "Use a plain folder name: no \u201C..\u201D, control characters or reserved names."
    if (!nested) {
        return if ('/' in trimmed || '\\' in trimmed || trimmed == "." || trimmed == "..") invalid else null
    }
    if (trimmed.startsWith("/") || trimmed.startsWith("\\") || trimmed.startsWith("~") ||
        Regex("""^[A-Za-z]:""").containsMatchIn(trimmed)
    ) {
        return "The folder has to stay inside this workspace."
    }
    val segments = trimmed.split('/', '\\').filter { it.isNotEmpty() && it != "." }
    return if (segments.isEmpty() || segments.any { it == ".." }) invalid else null
}

/** RN: apps/mobile/src/lib/newFolder.ts:74-80. */
fun newFolderNameReady(name: String, nested: Boolean, startPath: String): Boolean {
    if (name.trim().isEmpty()) return false
    if (!nested) return true
    val start = startPath.trim().split('/', '\\').filter { it.isNotEmpty() && it != "." }
    if (start.isEmpty()) return true
    val current = name.trim().split('/', '\\').filter { it.isNotEmpty() && it != "." }
    return current.joinToString("/") != start.joinToString("/")
}
