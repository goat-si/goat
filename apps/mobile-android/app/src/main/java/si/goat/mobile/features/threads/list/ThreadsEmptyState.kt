package si.goat.mobile.features.threads.list

import java.util.Locale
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
    /** The computer no longer knows this phone. Only pairing again helps. */
    val needsPairing: Boolean = false,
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
        needsPairing = true,
        isOffline = isOffline,
    )

    is CoreConnectionState.Connected -> if (isClientUnsupported) {
        // The connection is up, and no list will ever come over it.
        ThreadsCatalogEmptyInput(
            isLoadingConnections = isLoadingConnections,
            hasConnections = true,
            connectionPhase = ThreadsCatalogConnectionPhase.UNSUPPORTED,
            isOffline = isOffline,
        )
    } else if (isOffline) {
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

private fun isKoreanLocale(locale: Locale): Boolean =
    locale.language.equals(Locale.KOREAN.language, ignoreCase = true)

/**
 * Exact 1:1 port of RN `deriveHomeEmptyState` (`features/home/home-empty-state.ts:18-114`),
 * localized for Korean when [locale] is Korean so non-Compose callers never surface English copy.
 */
internal fun deriveThreadsEmptyState(
    catalogState: ThreadsCatalogEmptyInput,
    projectCount: Int,
    locale: Locale = Locale.getDefault(),
): ThreadsEmptyState {
    val ko = isKoreanLocale(locale)
    val base = when {
        catalogState.isLoadingConnections -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.LOADING_ENVIRONMENTS,
            title = if (ko) "환경 불러오는 중" else "Loading environments",
            detail = if (ko) "이 기기에 저장된 환경을 확인하고 있어요." else "Checking saved environments on this device.",
            loading = true,
            showSkeleton = true,
            showsAddEnvironment = false,
            actionKind = null,
        )

        !catalogState.hasConnections -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.CONNECT_YOUR_HUB,
            title = if (ko) "컴퓨터를 연결하세요" else "Connect your computer",
            detail = if (ko) {
                "컴퓨터에 표시된 QR 코드를 스캔하면 이곳에서 세션을 확인할 수 있습니다."
            } else {
                "Scan the QR code your computer shows to see its sessions here."
            },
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
                    title = if (ko) "지원되지 않는 클라이언트" else "Client not supported",
                    detail = customError ?: if (ko) {
                        "호환되는 버전을 사용하도록 GOAT Mobile 또는 GOAT Desktop을 업데이트하세요."
                    } else {
                        "Update GOAT Mobile or GOAT Desktop so both use a compatible version."
                    },
                    loading = false,
                    showSkeleton = false,
                    showsAddEnvironment = !catalogState.hasReadyEnvironment,
                    actionKind = ThreadsEmptyActionKind.MANAGE_MACHINES,
                    customErrorDetail = customError,
                )

                catalogState.isOffline || catalogState.connectionPhase == ThreadsCatalogConnectionPhase.OFFLINE ->
                    ThreadsEmptyState(
                        kind = ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_OFFLINE,
                        title = if (ko) "환경을 사용할 수 없음" else "Environment unavailable",
                        detail = customError ?: if (ko) {
                            "휴대전화가 오프라인이거나 기기에 연결할 수 없습니다. 네트워크를 확인한 뒤 다시 시도하세요."
                        } else {
                            "This phone is offline or cannot reach your machine. Check your network, then retry."
                        },
                        loading = false,
                        showSkeleton = false,
                        showsAddEnvironment = !catalogState.hasReadyEnvironment,
                        actionKind = if (catalogState.needsPairing) ThreadsEmptyActionKind.PAIR else ThreadsEmptyActionKind.RETRY,
                        customErrorDetail = customError,
                    )

                else -> ThreadsEmptyState(
                    kind = ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_SAVED,
                    title = if (ko) "환경을 사용할 수 없음" else "Environment unavailable",
                    detail = customError ?: if (ko) {
                        "저장된 환경이 오프라인 상태예요. URL을 확인하거나 환경을 시작한 뒤 다시 시도하세요."
                    } else {
                        "The saved environment is offline. Check the URL or start the environment, then retry."
                    },
                    loading = false,
                    showSkeleton = false,
                    showsAddEnvironment = !catalogState.hasReadyEnvironment,
                    actionKind = if (catalogState.needsPairing) ThreadsEmptyActionKind.PAIR else ThreadsEmptyActionKind.RETRY,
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
            title = if (catalogState.hasReadyEnvironment) {
                if (ko) "스레드 불러오는 중" else "Loading threads"
            } else {
                if (ko) "환경에 연결 중" else "Connecting to environment"
            },
            detail = if (ko) {
                "저장된 환경에서 프로젝트와 스레드를 불러오는 중입니다."
            } else {
                "Loading projects and threads from the saved environment."
            },
            loading = true,
            showSkeleton = true,
            showsAddEnvironment = false,
            actionKind = null,
        )

        projectCount == 0 && catalogState.hasLoadedShellSnapshot -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.NO_PROJECTS_FOUND,
            title = if (ko) "프로젝트를 찾을 수 없음" else "No projects found",
            detail = if (ko) {
                "연결된 환경에 등록된 프로젝트가 없습니다. 컴퓨터에서 프로젝트를 추가하거나 바로 스레드를 시작하세요."
            } else {
                "The connected environment did not report any projects. Add a project on your computer or start a thread."
            },
            loading = false,
            showSkeleton = false,
            showsAddEnvironment = !catalogState.hasReadyEnvironment,
            actionKind = ThreadsEmptyActionKind.NEW_THREAD,
        )

        else -> ThreadsEmptyState(
            kind = ThreadsEmptyStateKind.NO_THREADS_YET,
            title = if (ko) "아직 스레드가 없습니다" else "No threads yet",
            detail = if (ko) {
                "스레드를 시작하면 에이전트가 연결된 기기에서 바로 작업을 시작합니다."
            } else {
                "Start a thread and an agent gets to work on one of your machines."
            },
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
 * Exact 1:1 port of RN `v2ListEmpty` (`features/home/HomeScreen.tsx:947-990`),
 * localized for Korean when [locale] is Korean so direct callers match `values-ko/threads_strings.xml`.
 */
internal fun deriveThreadsFilteredEmptyState(
    searchQuery: String,
    isSearchPending: Boolean,
    searchFailed: Boolean,
    selectedProjectTitle: String?,
    selectedMachineLabel: String?,
    locale: Locale = Locale.getDefault(),
): ThreadsFilteredEmptyState {
    val ko = isKoreanLocale(locale)
    val hasSearchQuery = searchQuery.trim().isNotEmpty()
    return when {
        hasSearchQuery && isSearchPending -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.SEARCHING_MESSAGES,
            title = if (ko) "스레드 메시지 검색 중…" else "Searching thread messages…",
            detail = if (ko) "메시지에서 \"$searchQuery\" 검색 중." else "Looking for \"$searchQuery\" in messages.",
            query = searchQuery,
        )

        hasSearchQuery && searchFailed -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.SEARCH_FAILED,
            title = if (ko) "검색 실패" else "Search failed",
            detail = if (ko) {
                "\"$searchQuery\"에 대한 메시지를 검색할 수 없습니다. 검색어를 변경하여 다시 시도하세요."
            } else {
                "Couldn't search messages for \"$searchQuery\". Change the search to try again."
            },
            query = searchQuery,
        )

        hasSearchQuery -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_RESULTS,
            title = if (ko) "결과 없음" else "No results",
            detail = if (ko) {
                "\"$searchQuery\"와(과) 일치하는 스레드가 없습니다."
            } else {
                "No threads matching \"$searchQuery\"."
            },
            query = searchQuery,
        )

        !selectedProjectTitle.isNullOrBlank() -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_IN_PROJECT,
            title = if (ko) "${selectedProjectTitle}에 스레드가 없습니다" else "No threads in $selectedProjectTitle",
            detail = if (ko) "다른 프로젝트를 선택하거나 새 작업을 만드세요." else "Choose another project or create a new task.",
            scope = selectedProjectTitle,
        )

        !selectedMachineLabel.isNullOrBlank() -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_IN_ENVIRONMENT,
            title = if (ko) "${selectedMachineLabel}에 스레드가 없습니다" else "No threads in $selectedMachineLabel",
            detail = if (ko) "다른 환경을 선택하거나 새 작업을 만드세요." else "Choose another environment or create a new task.",
            scope = selectedMachineLabel,
        )

        else -> ThreadsFilteredEmptyState(
            kind = ThreadsFilteredEmptyKind.NO_THREADS_YET,
            title = if (ko) "아직 스레드가 없습니다" else "No threads yet",
            detail = if (ko) {
                "스레드를 시작하면 에이전트가 연결된 기기에서 바로 작업을 시작합니다."
            } else {
                "Start a thread and an agent gets to work on one of your machines."
            },
            offersNewThread = true,
        )
    }
}
