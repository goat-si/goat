package si.goat.mobile.core

/**
 * Deterministic preview chrome snapshots backing [PreviewGoatCoreClient.observeThreadChrome].
 * Never loaded on default app launch ([UnboundGoatCoreClient] returns `null`).
 */
internal object PreviewThreadChromeFixtures {
    fun snapshot(
        threadId: String,
        summary: ThreadSummary?,
        activeEnvironment: String,
    ): ThreadChromeSnapshot {
        val envId = summary?.environmentId?.takeIf { it.isNotBlank() } ?: "host-mac-lan"
        val envLabel = summary?.environmentName?.takeIf { it.isNotBlank() }
            ?: activeEnvironment.takeIf { it.isNotBlank() }
            ?: "Mac Studio (Office)"
        val project = summary?.projectName?.takeIf { it.isNotBlank() } ?: "goat"
        return ThreadChromeSnapshot(
            threadId = threadId,
            environmentId = envId,
            hasThreadCwd = true,
            hasWorkspaceRoot = true,
            canOpenTerminal = true,
            canOperateTerminal = true,
            liveTerminalCount = if (threadId == "thread-m3b") 1 else 0,
            localWorkspaceAvailable = true,
            projectScripts = listOf(
                ThreadProjectScript(
                    id = "test",
                    label = "Test",
                    command = "pnpm test",
                ),
                ThreadProjectScript(
                    id = "check",
                    label = ThreadChromeSnapshot.projectScriptMenuLabel("Check", runAsCheck = true),
                    command = "pnpm check",
                ),
            ),
            sideChat = ThreadSideChatRole.MainThread(canOpen = true),
            canReadComputerUseHistory = true,
            followAvailable = true,
            projectTitle = project,
            environmentLabel = envLabel,
        )
    }
}
