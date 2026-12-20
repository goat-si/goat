package si.goat.mobile.contactsheet

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.core.models.WorkspaceSnapshot

internal object ThreadsListB1RenderFixtures {

    fun buildPopulatedShelvesClient(): GoatCoreClient {
        val base = PreviewGoatCoreClient()
        val now = System.currentTimeMillis()
        val threads = listOf(
            ThreadSummary(
                id = "b1-approval",
                title = "Approve preview release build check",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "2m",
                needsAttention = true,
                environmentId = "host-mac-lan",
                isPinned = true,
                pullRequestState = PullRequestBadgeState.OPEN,
                pullRequestNumber = 6423,
                updatedEpochMs = now - 2 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-woke",
                title = "Follow up on Android navigation gate",
                projectName = "goat",
                environmentName = "cc-03 (Linux Builder)",
                updatedRelativeLabel = "12m",
                environmentId = "host-cc03-ts",
                updatedEpochMs = now - 12 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-active-parent",
                title = "Refactor Threads list rows to RN parity",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "24m",
                environmentId = "host-mac-lan",
                updatedEpochMs = now - 24 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-child-1",
                title = "Port shelf header styles",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "20m",
                environmentId = "host-mac-lan",
                updatedEpochMs = now - 20 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-child-2",
                title = "Verify Robolectric captures",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "15m",
                environmentId = "host-mac-lan",
                updatedEpochMs = now - 15 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-working-shelf",
                title = "Run full 3-flavor Gradle matrix",
                projectName = "goat",
                environmentName = "cc-03 (Linux Builder)",
                updatedRelativeLabel = "30m",
                environmentId = "host-cc03-ts",
                updatedEpochMs = now - 30 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-snoozed",
                title = "Review nightly TestFlight notes",
                projectName = "goat-docs",
                environmentName = "Cloud Hub EU",
                updatedRelativeLabel = "1h",
                environmentId = "host-cloud-pen",
                updatedEpochMs = now - 60 * 60_000L,
            ),
            ThreadSummary(
                id = "b1-settled",
                title = "Cutover SecureStore AES-GCM audit",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "1d",
                environmentId = "host-mac-lan",
                updatedEpochMs = now - 86_400_000L,
            ),
        )
        val metadata = mapOf(
            "b1-approval" to ThreadListItemMetadata(
                threadId = "b1-approval",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.APPROVAL,
                providerId = "claude",
                projectWorkspaceRoot = "~/Developer/goat",
                worktreePath = "~/.goat2/worktrees/a2",
                prRepository = "goat-si/goat",
            ),
            "b1-woke" to ThreadListItemMetadata(
                threadId = "b1-woke",
                environmentId = "host-cc03-ts",
                status = ThreadListStatus.READY,
                wokeAtEpochMs = now - 60_000L,
                providerId = "codex",
                projectWorkspaceRoot = "~/Developer/goat",
            ),
            "b1-active-parent" to ThreadListItemMetadata(
                threadId = "b1-active-parent",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.READY,
                providerId = "gemini",
                projectWorkspaceRoot = "~/Developer/goat",
                worktreePath = "~/.goat2/worktrees/threads-b1",
            ),
            "b1-child-1" to ThreadListItemMetadata(
                threadId = "b1-child-1",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.READY,
                launchedByThreadId = "b1-active-parent",
                providerId = "claude",
            ),
            "b1-child-2" to ThreadListItemMetadata(
                threadId = "b1-child-2",
                environmentId = "host-mac-lan",
                status = ThreadListStatus.READY,
                launchedByThreadId = "b1-active-parent",
                providerId = "codex",
            ),
            "b1-working-shelf" to ThreadListItemMetadata(
                threadId = "b1-working-shelf",
                environmentId = "host-cc03-ts",
                status = ThreadListStatus.READY,
                isWorkingShelfCandidate = true,
                providerId = "codex",
                projectWorkspaceRoot = "~/Developer/goat",
            ),
            "b1-snoozed" to ThreadListItemMetadata(
                threadId = "b1-snoozed",
                environmentId = "host-cloud-pen",
                snoozedUntilEpochMs = now + 3_600_000L,
                snoozedUntilLabel = "Today 18:00",
                providerId = "gemini",
                projectWorkspaceRoot = "~/Developer/goat-docs",
            ),
            "b1-settled" to ThreadListItemMetadata(
                threadId = "b1-settled",
                environmentId = "host-mac-lan",
                isSettled = true,
                historyArchive = si.goat.mobile.features.threads.ThreadHistoryArchive.ARCHIVED,
                settledEpochMs = now - 86_400_000L,
                providerId = "claude",
                projectWorkspaceRoot = "~/Developer/goat",
            ),
        )
        val draft = PendingThreadDraft(
            key = "draft-1",
            title = "Draft: update Android changelog",
            environmentId = "host-mac-lan",
            environmentLabel = "Mac Studio (Office)",
            projectKey = "goat",
            projectName = "goat",
        )
        return CustomThreadsListClient(
            base = base,
            threads = threads,
            metadata = metadata,
            drafts = listOf(draft),
            hasMore = false,
            hiddenCount = 0,
        )
    }

    fun buildSearchPromotionClient(): GoatCoreClient {
        val base = PreviewGoatCoreClient()
        val now = System.currentTimeMillis()
        val threads = listOf(
            ThreadSummary(
                id = "search-sub",
                title = "Pen relay reconnect jitter investigation",
                projectName = "goat",
                environmentName = "cc-03 (Linux Builder)",
                updatedRelativeLabel = "2m",
                environmentId = "host-cc03-ts",
                updatedEpochMs = now - 120_000L,
            ),
            ThreadSummary(
                id = "search-exact",
                title = "Relay",
                projectName = "goat",
                environmentName = "Mac Studio (Office)",
                updatedRelativeLabel = "3h",
                environmentId = "host-mac-lan",
                updatedEpochMs = now - 10_800_000L,
            ),
            ThreadSummary(
                id = "search-content",
                title = "Mobile transport stability notes",
                projectName = "goat-docs",
                environmentName = "Cloud Hub EU",
                updatedRelativeLabel = "1d",
                environmentId = "host-cloud-pen",
                updatedEpochMs = now - 86_400_000L,
            ),
        )
        val meta = mapOf(
            "search-sub" to ThreadListItemMetadata("search-sub", "host-cc03-ts", providerId = "codex"),
            "search-exact" to ThreadListItemMetadata("search-exact", "host-mac-lan", providerId = "claude"),
            "search-content" to ThreadListItemMetadata("search-content", "host-cloud-pen", providerId = "gemini"),
        )
        val matches = listOf(
            ThreadMessageSearchMatch(
                environmentId = "host-cloud-pen",
                threadId = "search-content",
                messageId = "msg-99",
                source = "assistant",
                snippet = "Confirmed relay handshake retry cap at 15s.",
            ),
        )
        return CustomThreadsListClient(
            base = base,
            threads = threads,
            metadata = meta,
            drafts = emptyList(),
            hasMore = false,
            hiddenCount = 0,
            searchMatches = matches,
        )
    }

    fun buildPagingClient(failLoadMore: Boolean): GoatCoreClient {
        val base = PreviewGoatCoreClient()
        return CustomThreadsListClient(
            base = base,
            threads = base.workspace.value.threads,
            metadata = base.threadsListMetadata.value,
            drafts = emptyList(),
            hasMore = true,
            hiddenCount = 5,
            failNextPage = failLoadMore,
        )
    }

    private class CustomThreadsListClient(
        private val base: PreviewGoatCoreClient,
        threads: List<ThreadSummary>,
        private val metadata: Map<String, ThreadListItemMetadata>,
        drafts: List<PendingThreadDraft>,
        private val hasMore: Boolean,
        private val hiddenCount: Int,
        private val searchMatches: List<ThreadMessageSearchMatch> = emptyList(),
        private val failNextPage: Boolean = false,
    ) : GoatCoreClient by base, ThreadsTerminalClient by base, ThreadsListClient {
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(
                threads = threads,
                threadPagination = ThreadPageCursor(
                    nextCursor = if (hasMore) "p2" else null,
                    hasMore = hasMore,
                ),
            ),
        )
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> =
            MutableStateFlow(metadata)
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> =
            MutableStateFlow(drafts)

        override suspend fun loadThreadsIndexPage(
            request: ThreadsIndexPageRequest,
        ): CoreValueResult<ThreadsIndexPageResult> {
            if (request.searchQuery.isNotBlank()) {
                return CoreValueResult.Success(
                    ThreadsIndexPageResult(
                        threads = workspace.value.threads,
                        metadataByThreadId = metadata,
                        hasMore = false,
                        hiddenCount = 0,
                        messageMatches = searchMatches,
                    ),
                )
            }
            if (failNextPage && request.limit > 10) {
                return CoreValueResult.Failure("Host timed out", isUnavailable = false)
            }
            return CoreValueResult.Success(
                ThreadsIndexPageResult(
                    threads = workspace.value.threads,
                    metadataByThreadId = metadata,
                    hasMore = hasMore,
                    hiddenCount = hiddenCount,
                ),
            )
        }

        override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) =
            CoreActionResult.Accepted

        override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) =
            CoreActionResult.Accepted

        override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> =
            CoreValueResult.Success(emptyMap())
    }
}
