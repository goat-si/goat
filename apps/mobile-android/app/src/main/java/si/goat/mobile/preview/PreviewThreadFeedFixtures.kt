package si.goat.mobile.preview

import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCommandAction
import si.goat.mobile.features.threads.ThreadFeedCommandActionType
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.media.TurnArtifactTarget

/** Demo turn items for the work log, following RN `apps/mobile/src/lib/threadActivity.ts:793-1023`. */
internal fun previewThreadFeed(items: List<ThreadFeedItem>): ThreadFeedSource {
    val base = System.currentTimeMillis() - 10_000
    val prompt = items.first { it.id == "msg-1" }
    val reply = items.first { it.id == "msg-6" }
    fun work(
        id: String, run: String, kind: ThreadFeedItemKind, label: String, at: Long,
        action: ThreadFeedToolAction = ThreadFeedToolAction.OTHER, failed: Boolean = false,
        subagent: ThreadFeedSubagent? = null,
    ) = ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
        id, base + at, run, kind = kind,
        lifecycle = if (failed) ThreadFeedLifecycle.FAILED else ThreadFeedLifecycle.COMPLETED,
        action = action, label = label, indicatesFailure = failed, subagent = subagent,
    ))
    val completedReply = ThreadFeedItem(
        "demo-reply", ThreadMessageKind.ASSISTANT, "Assistant",
        "The initial Android verification is complete. The thread screen now groups work by turn, so the " +
            "conversation remains readable while the details of each tool call stay available on demand.\n\n" +
            "The layout was checked at narrow and wide window sizes. The feed, pending requests, and composer " +
            "remain aligned in the same chat column. Long messages wrap within the available width, while " +
            "controls keep their labels and touch targets.\n\n" +
            "The preview also exercises the request flow. An approval can be answered from the thread or from " +
            "Inbox, and either action clears the corresponding pending request. A question stays open while its " +
            "options are selected; submitting the answers or dismissing the request clears the card.\n\n" +
            "The remaining work is to review the running turn and inspect the failed check. Expand the work log " +
            "to see the individual operations and their details before deciding whether another run is needed.",
        "5m",
        artifacts = listOf(TurnArtifactTarget("art_demoreport", "art_demoreport", "Release readiness report", 3)),
    )
    return ThreadFeedSource(
        entries = listOf(
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(prompt, "run-settled", createdAt = base + 1000)),
            work(
                "demo-command", "run-settled", ThreadFeedItemKind.COMMAND_EXECUTION,
                "Ran verification", 2000, ThreadFeedToolAction.COMMAND,
            ),
            work(
                "demo-edit", "run-settled", ThreadFeedItemKind.FILE_CHANGE,
                "Changed files", 3000, ThreadFeedToolAction.EDIT,
            ),
            ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                "demo-read", base + 4000, "run-settled", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                lifecycle = ThreadFeedLifecycle.COMPLETED, label = "Read files",
                commandActions = listOf(
                    ThreadFeedCommandAction(ThreadFeedCommandActionType.READ, "app/src/main.kt"),
                    ThreadFeedCommandAction(ThreadFeedCommandActionType.READ, "app/src/theme.kt"),
                ),
            )),
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(completedReply, "run-settled", createdAt = base + 5000)),
            work(
                "demo-failed-tool", "run-settled", ThreadFeedItemKind.DYNAMIC_TOOL, "A check failed", 6000,
                failed = true,
            ),
            work(
                "demo-agent-1", "run-settled", ThreadFeedItemKind.SUBAGENT, "Review", 7000,
                subagent = ThreadFeedSubagent("review", "Review", ThreadFeedSubagentStatus.COMPLETED, "Done"),
            ),
            work(
                "demo-agent-2", "run-settled", ThreadFeedItemKind.SUBAGENT, "Tests", 8000,
                subagent = ThreadFeedSubagent("tests", "Tests", ThreadFeedSubagentStatus.COMPLETED, "Done"),
            ),
            ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                "demo-provider-error", base + 9000, "run-failed", kind = ThreadFeedItemKind.ERROR,
                lifecycle = ThreadFeedLifecycle.FAILED, label = "Provider error",
                detail = "The provider stopped unexpectedly.",
            )),
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(reply, "run-live", createdAt = base + 10000)),
        ),
        latestRun = ThreadFeedRun("run-live", ThreadFeedRunStatus.RUNNING, startedAt = base + 10000),
        activeWorkStartedAt = base + 10000,
    )
}
