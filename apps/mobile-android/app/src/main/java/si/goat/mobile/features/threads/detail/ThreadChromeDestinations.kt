package si.goat.mobile.features.threads.detail

import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Where the thread header controls navigate or dispatch.
 *
 * Mirrors iOS `ThreadChromeDestinations`: every destination is nullable, and any action whose
 * destination is `null` stays hidden so unregistered routes never render dead controls.
 */
data class ThreadChromeDestinations(
    val returnToThread: (() -> Unit)? = null,
    val openFiles: (() -> Unit)? = null,
    val closeFiles: (() -> Unit)? = null,
    val openTerminal: ((terminalId: String?) -> Unit)? = null,
    val openBrowser: (() -> Unit)? = null,
    val openGitOverview: (() -> Unit)? = null,
    val mergeBack: (() -> Unit)? = null,
    val openBoard: (() -> Unit)? = null,
    val copyThread: (() -> Unit)? = null,
    val openFind: (() -> Unit)? = null,
    val openHistorySearch: ((query: String) -> Unit)? = null,
    val runProjectScript: ((scriptId: String) -> Unit)? = null,
    val openSideChat: (() -> Unit)? = null,
    /** Starts another side chat. Set only while the thread shows one already. */
    val newSideChat: (() -> Unit)? = null,
    val backToMainThread: (() -> Unit)? = null,
    val archiveSideChat: (() -> Unit)? = null,
    val deleteSideChat: (() -> Unit)? = null,
    val openComputerUseHistory: (() -> Unit)? = null,
    val followThread: (() -> Unit)? = null,
    val stopFollowing: (() -> Unit)? = null,
    val restoreWorkspace: (() -> Unit)? = null,
    val pauseGoal: (() -> Unit)? = null,
    val resumeGoal: (() -> Unit)? = null,
    val clearGoal: (() -> Unit)? = null,
    val resumeQueue: (() -> Unit)? = null,
    val revertCheckpoint: (() -> Unit)? = null,
) {
    /** Fills in local-only actions (Copy thread, Find in thread, Search history, Board sheet) unless already provided. */
    fun withLocalActions(
        copyThread: (() -> Unit)? = null,
        openFind: (() -> Unit)? = null,
        openBoard: (() -> Unit)? = null,
        openHistorySearch: ((query: String) -> Unit)? = null,
    ): ThreadChromeDestinations = copy(
        copyThread = this.copyThread ?: copyThread,
        openFind = this.openFind ?: openFind,
        openBoard = this.openBoard ?: openBoard,
        openHistorySearch = this.openHistorySearch ?: openHistorySearch,
    )

    companion object {
        val None = ThreadChromeDestinations()

        /**
         * Builds route-backed destinations through [navigator], filling optional thread-action
         * closures whenever the caller/host supports them. Every route-backed destination stays
         * `null` while `navigator.canOpen(routeName)` is false so unregistered routes never render
         * dead controls.
         */
        fun routed(
            navigator: GoatNavigator,
            ref: GoatThreadRef,
            cwd: String? = null,
            projectName: String? = null,
            openBoard: (() -> Unit)? = null,
            openFind: (() -> Unit)? = null,
            openHistorySearch: ((query: String) -> Unit)? = null,
            openSideChat: (() -> Unit)? = null,
            backToMainThread: (() -> Unit)? = null,
            archiveSideChat: (() -> Unit)? = null,
            openComputerUseHistory: (() -> Unit)? = null,
            mergeBack: (() -> Unit)? = null,
            followThread: (() -> Unit)? = null,
            stopFollowing: (() -> Unit)? = null,
            restoreWorkspace: (() -> Unit)? = null,
            pauseGoal: (() -> Unit)? = null,
            resumeGoal: (() -> Unit)? = null,
            clearGoal: (() -> Unit)? = null,
            resumeQueue: (() -> Unit)? = null,
            /** The thread as its live view has to be asked for, see [liveViewThreadRef]. */
            liveViewThread: () -> GoatThreadRef = { ref },
        ): ThreadChromeDestinations {
            val hasEnv = ref.environmentId.isNotBlank()
            val filesOpen = hasEnv && navigator.canOpen(GoatRouteName.ThreadFiles)
            val terminalOpen = hasEnv && navigator.canOpen(GoatRouteName.ThreadTerminal)
            val browserOpen = hasEnv && navigator.canOpen(GoatRouteName.ThreadBrowserPreview)
            val gitOpen = hasEnv && navigator.canOpen(GoatRouteName.GitOverview)
            return ThreadChromeDestinations(
                openFiles = if (filesOpen) {
                    {
                        navigator.navigate(
                            GoatRoute.ThreadFiles(
                                GoatFilesScope(
                                    environmentId = ref.environmentId,
                                    threadId = ref.threadId,
                                    cwd = cwd,
                                    projectName = projectName,
                                ),
                            ),
                        )
                    }
                } else {
                    null
                },
                openTerminal = if (terminalOpen) {
                    { terminalId ->
                        val target = terminalId?.let { GoatTerminalTarget.Existing(it) }
                            ?: GoatTerminalTarget.New
                        navigator.navigate(GoatRoute.ThreadTerminal(ref, terminal = target))
                    }
                } else {
                    null
                },
                // Without a tab the browser screen offers to open the first page.
                openBrowser = if (browserOpen) {
                    { navigator.navigate(GoatRoute.ThreadBrowserPreview(liveViewThread())) }
                } else {
                    null
                },
                runProjectScript = if (terminalOpen) {
                    { scriptId ->
                        navigator.navigate(
                            GoatRoute.ThreadTerminal(
                                ref,
                                terminal = GoatTerminalTarget.ProjectScript(scriptId),
                            ),
                        )
                    }
                } else {
                    null
                },
                openGitOverview = if (gitOpen) {
                    { navigator.navigate(GoatRoute.GitOverview(ref)) }
                } else {
                    null
                },
                mergeBack = mergeBack,
                openBoard = openBoard,
                openFind = openFind,
                openHistorySearch = openHistorySearch,
                openSideChat = openSideChat,
                backToMainThread = backToMainThread,
                archiveSideChat = archiveSideChat,
                openComputerUseHistory = openComputerUseHistory,
                followThread = followThread,
                stopFollowing = stopFollowing,
                restoreWorkspace = restoreWorkspace,
                pauseGoal = pauseGoal,
                resumeGoal = resumeGoal,
                clearGoal = clearGoal,
                resumeQueue = resumeQueue,
            )
        }
    }
}
