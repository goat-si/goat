package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.CoreConnectionState

/** RN `EnvironmentConnectionPhase` (`state/workspaceModel.ts:36-65`). */
enum class ThreadsCatalogConnectionPhase {
    AVAILABLE,
    CONNECTING,
    RECONNECTING,
    CONNECTED,
    OFFLINE,
    ERROR,
    UNSUPPORTED,
}

/** RN `HomeEmptyStateActionKind` (`features/home/home-empty-state.ts:7`). */
enum class ThreadsEmptyActionKind {
    PAIR,
    RETRY,
    NEW_THREAD,
    MANAGE_MACHINES,
}

enum class ThreadsEmptyStateKind {
    LOADING_ENVIRONMENTS,
    CONNECT_YOUR_HUB,
    CLIENT_NOT_SUPPORTED,
    ENVIRONMENT_UNAVAILABLE_OFFLINE,
    ENVIRONMENT_UNAVAILABLE_SAVED,
    LOADING_THREADS,
    CONNECTING_TO_ENVIRONMENT,
    NO_PROJECTS_FOUND,
    NO_THREADS_YET,
}

/** RN `WorkspaceState` subset read by `deriveHomeEmptyState` (`features/home/home-empty-state.ts:18-114`). */
data class ThreadsCatalogEmptyInput(
    val isLoadingConnections: Boolean = false,
    val hasConnections: Boolean = false,
    val hasReadyEnvironment: Boolean = false,
    val hasConnectingEnvironment: Boolean = false,
    val hasSyncingConnectedEnvironment: Boolean = false,
    val hasLoadedShellSnapshot: Boolean = false,
    val connectionPhase: ThreadsCatalogConnectionPhase = ThreadsCatalogConnectionPhase.AVAILABLE,
    val connectionError: String? = null,
    val isOffline: Boolean = false,
)

/** RN `HomeEmptyState` (`features/home/home-empty-state.ts:9-16`). */
data class ThreadsEmptyState(
    val kind: ThreadsEmptyStateKind,
    val title: String,
    val detail: String,
    val loading: Boolean,
    val showSkeleton: Boolean,
    val showsAddEnvironment: Boolean,
    val actionKind: ThreadsEmptyActionKind?,
    val customErrorDetail: String? = null,
)

/** RN `isWorkspaceCatalogPending` (`state/workspaceModel.ts:117-122`). */
internal fun isWorkspaceCatalogPending(state: ThreadsCatalogEmptyInput): Boolean =
    !state.isOffline && (state.hasConnectingEnvironment || state.hasSyncingConnectedEnvironment)

/**
 * Projects Android's [CoreConnectionState] and snapshot flags into RN's [ThreadsCatalogEmptyInput]
 * (`state/workspaceModel.ts:36-109`).
 */
internal fun toThreadsCatalogEmptyInput(
    connectionState: CoreConnectionState,
    isOffline: Boolean,
    isLoading: Boolean,
    hasConnections: Boolean,
    hasLoadedShellSnapshot: Boolean,
    isLoadingConnections: Boolean = false,
    isClientUnsupported: Boolean = false,
): ThreadsCatalogEmptyInput = when (connectionState) {
    is CoreConnectionState.Unbound -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections || isLoading,
        hasConnections = hasConnections,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = false,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = if (isOffline) ThreadsCatalogConnectionPhase.OFFLINE else ThreadsCatalogConnectionPhase.AVAILABLE,
        isOffline = isOffline,
    )

    CoreConnectionState.Disconnected -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections,
        hasConnections = hasConnections,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = false,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = if (isOffline) ThreadsCatalogConnectionPhase.OFFLINE else ThreadsCatalogConnectionPhase.AVAILABLE,
        isOffline = isOffline,
    )

    is CoreConnectionState.Connecting -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections,
        hasConnections = true,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = !isOffline,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = if (isOffline) ThreadsCatalogConnectionPhase.OFFLINE else ThreadsCatalogConnectionPhase.CONNECTING,
        isOffline = isOffline,
    )

    is CoreConnectionState.Reconnecting -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections,
        hasConnections = true,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = !isOffline,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = if (isOffline) ThreadsCatalogConnectionPhase.OFFLINE else ThreadsCatalogConnectionPhase.RECONNECTING,
        isOffline = isOffline,
    )

    is CoreConnectionState.Error -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections,
        hasConnections = true,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = false,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = when {
            isClientUnsupported -> ThreadsCatalogConnectionPhase.UNSUPPORTED
            isOffline -> ThreadsCatalogConnectionPhase.OFFLINE
            else -> ThreadsCatalogConnectionPhase.ERROR
        },
        connectionError = connectionState.message.trim().takeIf { it.isNotEmpty() },
        isOffline = isOffline,
    )

    is CoreConnectionState.AuthExpired -> ThreadsCatalogEmptyInput(
        isLoadingConnections = isLoadingConnections,
        hasConnections = true,
        hasReadyEnvironment = false,
        hasConnectingEnvironment = false,
        hasSyncingConnectedEnvironment = false,
        hasLoadedShellSnapshot = false,
        connectionPhase = if (isOffline) ThreadsCatalogConnectionPhase.OFFLINE else ThreadsCatalogConnectionPhase.ERROR,
        connectionError = connectionState.message.trim().takeIf { it.isNotEmpty() },
        isOffline = isOffline,
    )

    is CoreConnectionState.Connected -> if (isOffline) {
        ThreadsCatalogEmptyInput(
            isLoadingConnections = isLoadingConnections,
            hasConnections = true,
            hasReadyEnvironment = false,
            hasConnectingEnvironment = false,
            hasSyncingConnectedEnvironment = false,
            hasLoadedShellSnapshot = false,
            connectionPhase = ThreadsCatalogConnectionPhase.OFFLINE,
            isOffline = true,
        )
    } else {
        ThreadsCatalogEmptyInput(
            isLoadingConnections = isLoadingConnections,
            hasConnections = true,
            hasReadyEnvironment = true,
            hasConnectingEnvironment = false,
            hasSyncingConnectedEnvironment = isLoading,
            hasLoadedShellSnapshot = hasLoadedShellSnapshot,
            connectionPhase = ThreadsCatalogConnectionPhase.CONNECTED,
            isOffline = false,
        )
    }
}

/**
 * Exact 1:1 port of RN `deriveHomeEmptyState` (`features/home/home-empty-state.ts:18-114`).
 */
internal fun deriveThreadsEmptyState(
    catalogState: ThreadsCatalogEmptyInput,
    projectCount: Int,
): ThreadsEmptyState {
    val base = when {
        catalogState.isLoadingConnections -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.LOADING_ENVIRONMENTS,
            title = "Loading environments",
            detail = "Checking saved environments on this device.",
            loading = true,
            showSkeleton = true,
            showsAddEnvironment = false,
            actionKind = null,
        )

        !catalogState.hasConnections -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.CONNECT_YOUR_HUB,
            title = "Connect your hub",
            detail = "Scan the QR code your hub shows to see its sessions here.",
            loading = false,
            showSkeleton = false,
            showsAddEnvironment = true,
            actionKind = ThreadsEmptyActionKind.PAIR,
        )

        (catalogState.connectionPhase == ThreadsCatalogConnectionPhase.AVAILABLE ||
            catalogState.connectionPhase == ThreadsCatalogConnectionPhase.OFFLINE ||
            catalogState.connectionPhase == ThreadsCatalogConnectionPhase.ERROR ||
            catalogState.connectionPhase == ThreadsCatalogConnectionPhase.UNSUPPORTED) &&
            !catalogState.hasLoadedShellSnapshot -> {
            val customError = catalogState.connectionError?.takeIf { it.isNotBlank() }
            when {
                catalogState.connectionPhase == ThreadsCatalogConnectionPhase.UNSUPPORTED -> ThreadsEmptyState(
                    kind = ThreadsEmptyStateKind.CLIENT_NOT_SUPPORTED,
                    title = "Client not supported",
                    detail = customError ?: "Update GOAT Mobile or GOAT Desktop so both use a compatible version.",
                    loading = false,
                    showSkeleton = false,
                    showsAddEnvironment = !catalogState.hasReadyEnvironment,
                    actionKind = ThreadsEmptyActionKind.MANAGE_MACHINES,
                    customErrorDetail = customError,
                )

                catalogState.isOffline || catalogState.connectionPhase == ThreadsCatalogConnectionPhase.OFFLINE ->
                    ThreadsEmptyState(
                        kind = ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_OFFLINE,
                        title = "Environment unavailable",
                        detail = customError
                            ?: "This phone is offline or cannot reach your machine. Check your network, then retry.",
                        loading = false,
                        showSkeleton = false,
                        showsAddEnvironment = !catalogState.hasReadyEnvironment,
                        actionKind = ThreadsEmptyActionKind.RETRY,
                        customErrorDetail = customError,
                    )

                else -> ThreadsEmptyState(
                    kind = ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_SAVED,
                    title = "Environment unavailable",
                    detail = customError
                        ?: "The saved environment is offline. Check the URL or start the environment, then retry.",
                    loading = false,
                    showSkeleton = false,
                    showsAddEnvironment = !catalogState.hasReadyEnvironment,
                    actionKind = ThreadsEmptyActionKind.RETRY,
                    customErrorDetail = customError,
                )
            }
        }

        isWorkspaceCatalogPending(catalogState) -> ThreadsEmptyState(
            kind = if (catalogState.hasReadyEnvironment) {
                ThreadsEmptyStateKind.LOADING_THREADS
            } else {
                ThreadsEmptyStateKind.CONNECTING_TO_ENVIRONMENT
            },
            title = if (catalogState.hasReadyEnvironment) "Loading threads" else "Connecting to environment",
            detail = "Loading projects and threads from the saved environment.",
            loading = true,
            showSkeleton = true,
            showsAddEnvironment = false,
            actionKind = null,
        )

        projectCount == 0 && catalogState.hasLoadedShellSnapshot -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.NO_PROJECTS_FOUND,
            title = "No projects found",
            detail = "The connected environment did not report any projects. Add a project on your computer or start a thread.",
            loading = false,
            showSkeleton = false,
            showsAddEnvironment = !catalogState.hasReadyEnvironment,
            actionKind = ThreadsEmptyActionKind.NEW_THREAD,
        )

        else -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.NO_THREADS_YET,
            title = "No threads yet",
            detail = "Start a thread and an agent gets to work on one of your machines.",
            loading = false,
            showSkeleton = false,
            showsAddEnvironment = !catalogState.hasReadyEnvironment,
            actionKind = if (catalogState.hasReadyEnvironment) {
                ThreadsEmptyActionKind.NEW_THREAD
            } else {
                ThreadsEmptyActionKind.RETRY
            },
        )
    }
    return base.copy(
        showSkeleton = base.loading,
        showsAddEnvironment = !base.loading && !catalogState.hasReadyEnvironment,
    )
}

enum class ThreadsFilteredEmptyKind {
    SEARCHING_MESSAGES,
    SEARCH_FAILED,
    NO_RESULTS,
    NO_THREADS_IN_PROJECT,
    NO_THREADS_IN_ENVIRONMENT,
    NO_THREADS_YET,
}

/** RN `v2ListEmpty` (`features/home/HomeScreen.tsx:947-990`). */
data class ThreadsFilteredEmptyState(
    val kind: ThreadsFilteredEmptyKind,
    val title: String,
    val detail: String,
    val query: String? = null,
    val scope: String? = null,
    val offersNewThread: Boolean = false,
)

/**
 * Exact 1:1 port of RN `v2ListEmpty` (`features/home/HomeScreen.tsx:947-990`).
 */
internal fun deriveThreadsFilteredEmptyState(
    searchQuery: String,
    isSearchPending: Boolean,
    searchFailed: Boolean,
    selectedProjectTitle: String?,
    selectedMachineLabel: String?,
): ThreadsFilteredEmptyState {
    val hasSearchQuery = searchQuery.trim().isNotEmpty()
    return when {
        hasSearchQuery && isSearchPending -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.SEARCHING_MESSAGES,
            title = "Searching thread messages…",
            detail = "Looking for \"$searchQuery\" in messages.",
            query = searchQuery,
        )

        hasSearchQuery && searchFailed -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.SEARCH_FAILED,
            title = "Search failed",
            detail = "Couldn't search messages for \"$searchQuery\". Change the search to try again.",
            query = searchQuery,
        )

        hasSearchQuery -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_RESULTS,
            title = "No results",
            detail = "No threads matching \"$searchQuery\".",
            query = searchQuery,
        )

        !selectedProjectTitle.isNullOrBlank() -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_IN_PROJECT,
            title = "No threads in $selectedProjectTitle",
            detail = "Choose another project or create a new task.",
            scope = selectedProjectTitle,
        )

        !selectedMachineLabel.isNullOrBlank() -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_IN_ENVIRONMENT,
            title = "No threads in $selectedMachineLabel",
            detail = "Choose another environment or create a new task.",
            scope = selectedMachineLabel,
        )

        else -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_YET,
            title = "No threads yet",
            detail = "Start a thread and an agent gets to work on one of your machines.",
            offersNewThread = true,
        )
    }
}
