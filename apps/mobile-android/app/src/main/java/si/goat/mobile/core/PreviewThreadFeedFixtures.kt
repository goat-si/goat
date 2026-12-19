package si.goat.mobile.core

/** Demo turn items for the work log, following RN `apps/mobile/src/lib/threadActivity.ts:793-1023`. */
internal fun previewThreadFeed(items: List<ThreadFeedItem>): ThreadFeedSource {
    val base = System.currentTimeMillis() - 10_000
    val prompt = items.first { it.id == "msg-1" }
    val reply = items.first { it.id == "msg-6" }
    fun work(id: String, run: String, kind: ThreadFeedItemKind, label: String, at: Long, action: ThreadFeedToolAction = ThreadFeedToolAction.OTHER, failed: Boolean = false, subagent: ThreadFeedSubagent? = null) =
        ThreadFeedSourceEntry.Activity(ThreadFeedActivity(id, base + at, run, kind = kind, lifecycle = if (failed) ThreadFeedLifecycle.FAILED else ThreadFeedLifecycle.COMPLETED, action = action, label = label, indicatesFailure = failed, subagent = subagent))
    val completedReply = ThreadFeedItem("demo-reply", ThreadMessageKind.ASSISTANT, "Assistant", "The initial checks are complete.", "5m")
    return ThreadFeedSource(
        entries = listOf(
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(prompt, "run-settled", createdAt = base + 1000)),
            work("demo-command", "run-settled", ThreadFeedItemKind.COMMAND_EXECUTION, "Ran verification", 2000, ThreadFeedToolAction.COMMAND),
            work("demo-edit", "run-settled", ThreadFeedItemKind.FILE_CHANGE, "Changed files", 3000, ThreadFeedToolAction.EDIT),
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(completedReply, "run-settled", createdAt = base + 5000)),
            work("demo-failed-tool", "run-settled", ThreadFeedItemKind.DYNAMIC_TOOL, "A check failed", 6000, failed = true),
            work("demo-agent-1", "run-settled", ThreadFeedItemKind.SUBAGENT, "Review", 7000, subagent = ThreadFeedSubagent("review", "Review", ThreadFeedSubagentStatus.COMPLETED, "Done")),
            work("demo-agent-2", "run-settled", ThreadFeedItemKind.SUBAGENT, "Tests", 8000, subagent = ThreadFeedSubagent("tests", "Tests", ThreadFeedSubagentStatus.COMPLETED, "Done")),
            ThreadFeedSourceEntry.Activity(ThreadFeedActivity("demo-provider-error", base + 9000, "run-failed", kind = ThreadFeedItemKind.ERROR, lifecycle = ThreadFeedLifecycle.FAILED, label = "Provider error", detail = "The provider stopped unexpectedly.")),
            ThreadFeedSourceEntry.Message(ThreadFeedMessage(reply, "run-live", createdAt = base + 10000)),
        ),
        latestRun = ThreadFeedRun("run-live", ThreadFeedRunStatus.RUNNING, startedAt = base + 10000),
        activeWorkStartedAt = base + 10000,
    )
}
