package si.goat.mobile

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.util.Locale
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ProviderNativeReadOnlyBadge
import si.goat.mobile.features.threads.ThreadChildKindBadge
import si.goat.mobile.features.threads.agents.ThreadAgentsSheetContent
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardsView
import si.goat.mobile.features.threads.list.ThreadListV2LaunchGroupRow
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.LaunchGroupKindCounts
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.TurnThreadCardStatus
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.CrossThreadCall
import si.goat.mobile.features.threads.detail.resolveTurnThreadCardPresentation
import si.goat.mobile.features.threads.formatLaunchGroupSummary
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.resolveThreadChildKind
import si.goat.mobile.features.threads.resolveThreadChildKindBadgeColors
import si.goat.mobile.navigation.GoatThreadRef
import kotlin.math.pow

/**
 * Beta .19 P0 UX verification: unmistakable visual & semantic distinction between
 * Subagents (서브에이전트) and Launched Subthreads (하위 스레드), ported faithfully from
 * Desktop (`apps/web`) and RN (`apps/mobile` + `packages/client-runtime` + `packages/shared`):
 *
 * - Classification: `crates/goat2-contracts/src/card.rs:798-808`,
 *   `packages/shared/src/threadLaunchState.ts:53-86`,
 *   `packages/client-runtime/src/state/launchFold.ts:72-97,232-238`,
 *   `apps/web/src/sidebar/cardShell.ts:432-446`,
 *   `apps/web/src/agents/project.ts:11-16,113-114`
 * - Threads List fold breakdown + child row kind badges:
 *   `apps/mobile/src/features/threads/threadListV2LaunchFold.ts`,
 *   `apps/mobile/src/features/threads/thread-list-v2-group-rows.tsx`
 * - Thread Agents / Children sheet grouping + provider-native read-only cue:
 *   `apps/mobile/src/features/threads/ThreadAgentsSheet.tsx`,
 *   `apps/mobile/src/features/threads/SubagentRow.tsx`,
 *   `apps/mobile/src/features/threads/ProviderSubagentBar.tsx`
 * - Thread Detail inline TurnThreadCards:
 *   `apps/web/src/components/chat/TurnThreadCards.tsx`,
 *   `apps/web/src/components/chat/turnThreadTargets.ts`,
 *   `apps/mobile/src/features/threads/TurnThreadCards.tsx`,
 *   `packages/shared/src/turnThreadTargets.ts`
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19SubagentVsSubthreadTest {

    // ---- 1. Canonical Classification (Contracts + Desktop + RN) ----

    @Test
    fun canonicalClassificationDistinguishesSubagentDelegatedTaskSubthreadAndSideChat() {
        val nowMs = 1_766_000_000_000L

        // (a) Local subagent via kind="subagent" & parent.threadId
        val localSubagentJson = JSONObject()
            .put("id", "thr_sub_local")
            .put("kind", "subagent")
            .put("status", "running")
            .put("parent", JSONObject().put("threadId", "thr_root"))
        val localSubagentMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("env-local", "thr_sub_local"),
            cardEnvId = "env-local",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = localSubagentJson,
            nowMs = nowMs,
        )
        assertEquals(
            ThreadChildKind.SUBAGENT,
            resolveThreadChildKind(thread = sampleThread("thr_sub_local"), meta = localSubagentMeta, depth = 1),
        )

        // (b) Subagent via parent.threadId alone (even if kind="user" on legacy/relayed card)
        val parentOnlyJson = JSONObject()
            .put("id", "thr_sub_parent")
            .put("kind", "user")
            .put("status", "idle")
            .put("parent", JSONObject().put("threadId", "thr_root"))
        val parentOnlyMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("env-local", "thr_sub_parent"),
            cardEnvId = "env-local",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = parentOnlyJson,
            nowMs = nowMs,
        )
        assertEquals("thr_root", parentOnlyMeta.directParentThreadId)
        assertEquals(
            ThreadChildKind.SUBAGENT,
            resolveThreadChildKind(thread = sampleThread("thr_sub_parent"), meta = parentOnlyMeta, depth = 1),
        )

        // (c) Subagent via lineage.relationshipToParent == "subagent"
        val lineageSubagentJson = JSONObject()
            .put("id", "thr_sub_lineage")
            .put("kind", "user")
            .put("lineage", JSONObject().put("relationshipToParent", "subagent").put("parentThreadId", "thr_root"))
        val lineageSubagentMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("env-local", "thr_sub_lineage"),
            cardEnvId = "env-local",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = lineageSubagentJson,
            nowMs = nowMs,
        )
        assertEquals("subagent", lineageSubagentMeta.lineageRelationship)
        assertEquals(
            ThreadChildKind.SUBAGENT,
            resolveThreadChildKind(thread = sampleThread("thr_sub_lineage"), meta = lineageSubagentMeta, depth = 1),
        )

        // (d) Remote delegated task via task.create (launchedBy.kind="launch", via="delegate_task")
        val remoteDelegatedJson = JSONObject()
            .put("id", "thr_remote_task")
            .put("kind", "user")
            .put("machine", JSONObject().put("nodeId", "peer-linux").put("name", "Linux Box"))
            .put(
                "launchedBy",
                JSONObject()
                    .put("kind", "launch")
                    .put("via", "delegate_task")
                    .put("threadId", "thr_root")
                    .put("environmentId", "env-local"),
            )
        val remoteDelegatedMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("peer-linux", "thr_remote_task"),
            cardEnvId = "peer-linux",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = remoteDelegatedJson,
            nowMs = nowMs,
        )
        assertTrue(remoteDelegatedMeta.isRemoteDelegatedChild)
        assertEquals(
            ThreadChildKind.SUBAGENT,
            resolveThreadChildKind(thread = sampleThread("thr_remote_task", envId = "peer-linux"), meta = remoteDelegatedMeta, depth = 1),
        )

        // (e) Launched child thread via thread.launch (launchedBy.kind="launch", via!="delegate_task")
        val launchedSubthreadJson = JSONObject()
            .put("id", "thr_launched")
            .put("kind", "user")
            .put(
                "launchedBy",
                JSONObject()
                    .put("kind", "launch")
                    .put("via", "thread_launch")
                    .put("threadId", "thr_root"),
            )
        val launchedSubthreadMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("env-local", "thr_launched"),
            cardEnvId = "env-local",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = launchedSubthreadJson,
            nowMs = nowMs,
        )
        assertEquals(
            ThreadChildKind.SUBTHREAD,
            resolveThreadChildKind(thread = sampleThread("thr_launched"), meta = launchedSubthreadMeta, depth = 1),
        )

        // (f) Side chat (sideChatOf != null) — NEVER misclassified as subagent or subthread
        val sideChatJson = JSONObject()
            .put("id", "thr_side")
            .put("kind", "user")
            .put("sideChatOf", "thr_root")
        val sideChatMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-local",
            scopedId = HostScopedThreadId.format("env-local", "thr_side"),
            cardEnvId = "env-local",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = sideChatJson,
            nowMs = nowMs,
        )
        assertEquals(
            ThreadChildKind.SIDE_CHAT,
            resolveThreadChildKind(thread = sampleThread("thr_side"), meta = sideChatMeta, depth = 0),
        )

        // (g) Normal top-level user thread — silent (null, PHIL-02)
        val rootMeta = ThreadListItemMetadata(threadId = "thr_root", environmentId = "env-local")
        assertNull(resolveThreadChildKind(thread = sampleThread("thr_root"), meta = rootMeta, depth = 0))
    }

    // ---- 2. Fold Summary Formatting (EN & KO, Single-Kind & Mixed-Kind) ----

    @Test
    fun foldSummaryFormattingDistinguishesSubthreadsSubagentsAndMixedInEnAndKo() {
        // Pure RN launchGroupSummaryText parity (no subthread/subagent breakdown in Home Threads List).
        assertEquals(
            "1 thread",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 1, subthreadCount = 1), Locale.US),
        )
        assertEquals(
            "5 threads · 2 running",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 5, subthreadCount = 5, workingCount = 2), Locale.US),
        )
        assertEquals(
            "스레드 5 · 2개 실행 중",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 5, subthreadCount = 5, workingCount = 2), Locale.KOREA),
        )

        assertEquals(
            "1 thread",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 1, subagentCount = 1), Locale.US),
        )
        assertEquals(
            "2 threads · 1 needs you",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 2, subagentCount = 2, attentionCount = 1), Locale.US),
        )
        assertEquals(
            "스레드 2 · 1건 확인 필요",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 2, subagentCount = 2, attentionCount = 1), Locale.KOREA),
        )

        val mixed = LaunchGroupKindCounts(totalCount = 5, subthreadCount = 3, subagentCount = 2, attentionCount = 1, workingCount = 1)
        assertEquals("5 threads · 1 running · 1 needs you", formatLaunchGroupSummary(mixed, Locale.US))
        assertEquals("스레드 5 · 1개 실행 중 · 1건 확인 필요", formatLaunchGroupSummary(mixed, Locale.KOREA))
    }

    // ---- 3. Threads List Partition: Mixed Fold + Child Row Kinds ----

    @Test
    fun threadsListPartitionTagsExpandedChildRowsAndFoldSummaryWithMixedCounts() {
        val parent = sampleThread("thr_root", envId = "hub", updated = 500)
        val subthread1 = sampleThread("thr_launch_1", envId = "hub", updated = 490)
        val subthread2 = sampleThread("thr_launch_2", envId = "hub", updated = 480)
        val remoteSubagent = sampleThread("thr_task_1", envId = "peer-1", updated = 485)
        val meta = mapOf(
            parent.id to ThreadListItemMetadata(parent.id, "hub"),
            subthread1.id to ThreadListItemMetadata(
                threadId = subthread1.id,
                environmentId = "hub",
                launchedByThreadId = parent.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
            ),
            subthread2.id to ThreadListItemMetadata(
                threadId = subthread2.id,
                environmentId = "hub",
                launchedByThreadId = parent.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
                status = ThreadListStatus.WORKING,
            ),
            remoteSubagent.id to ThreadListItemMetadata(
                threadId = remoteSubagent.id,
                environmentId = "peer-1",
                launchedByThreadId = parent.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                isRemoteDelegatedChild = true,
                status = ThreadListStatus.APPROVAL,
            ),
        )

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(parent, subthread1, subthread2, remoteSubagent),
                metadataByThreadId = meta,
                launchGroupsExpanded = mapOf("hub:${parent.id}" to true),
            ),
        )

        val group = result.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertEquals(3, group.kindCounts.totalCount)
        assertEquals(3, group.kindCounts.subthreadCount)
        assertEquals(0, group.kindCounts.subagentCount)
        assertEquals("3 threads · 1 running · 1 needs you", group.label)

        val rowsById = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().associateBy { it.thread.id }
        assertNull("Normal root thread stays silent", rowsById[parent.id]?.childKind)
        assertNull("Home Threads List rows carry no kind badges", rowsById[subthread1.id]?.childKind)
        assertNull("Home Threads List rows carry no kind badges", rowsById[subthread2.id]?.childKind)
        assertNull("Home Threads List rows carry no kind badges", rowsById[remoteSubagent.id]?.childKind)
    }

    // ---- 4. Thread Agents / Children Sheet Projection & Grouping ----

    @Test
    fun agentsSheetProjectionGroupsSubagentsNativeReadOnlyAndLaunchedSubthreadsWithoutDuplicates() {
        val parentRef = GoatThreadRef("env-hub", "thr_root")
        val snapshot = ThreadDetailSnapshot(
            threadId = HostScopedThreadId.format("env-hub", "thr_root"),
            title = "Parent Thread",
            environmentName = "Hub Mac",
            modelLabel = "gpt-6",
            isStreaming = false,
            items = listOf(
                ThreadFeedItem(
                    id = "item-sub-native",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "Native Researcher",
                    body = "",
                    timestampLabel = "now",
                    runId = "run-1",
                    createdAtEpochMs = 1_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-native",
                        title = "Native Researcher",
                        status = SubagentRunStatus.COMPLETED,
                        providerId = "claude",
                        modelLabel = "claude-sonnet-4",
                        isProviderNative = true,
                    ),
                ),
                ThreadFeedItem(
                    id = "item-sub-app",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "Local Worker",
                    body = "",
                    timestampLabel = "now",
                    runId = "run-1",
                    createdAtEpochMs = 2_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-local",
                        title = "Local Worker",
                        status = SubagentRunStatus.RUNNING,
                        childThreadId = "thr_sub_local",
                        providerId = "codex",
                        modelLabel = "gpt-6",
                        isProviderNative = false,
                    ),
                ),
            ),
        )
        val localSubSummary = sampleThread(
            id = HostScopedThreadId.format("env-hub", "thr_sub_local"),
            envId = "env-hub",
            title = "Local Worker",
            isRunning = true,
            updated = 2_000L,
        )
        val remoteTaskSummary = sampleThread(
            id = HostScopedThreadId.format("env-linux", "thr_remote_task"),
            envId = "env-linux",
            envName = "Linux Box",
            title = "Remote Build Agent",
            isRunning = true,
            updated = 2_500L,
        )
        val launchedThreadSummary = sampleThread(
            id = HostScopedThreadId.format("env-hub", "thr_launched_1"),
            envId = "env-hub",
            title = "Launched Follow-up Lane",
            updated = 3_000L,
        )
        val sideChatSummary = sampleThread(
            id = HostScopedThreadId.format("env-hub", "thr_side_1"),
            envId = "env-hub",
            title = "Quick Side Chat",
            updated = 3_100L,
        )
        val workspace = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub Mac", "Direct LAN"),
            activeEnvironmentName = "Hub Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(localSubSummary, remoteTaskSummary, launchedThreadSummary, sideChatSummary),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary("env-hub", "Hub Mac", ConnectionRouteKind.DIRECT_LAN, "local", isActive = true, isOnline = true),
                HostConnectionSummary("env-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
            ),
        )
        val metadata = mapOf(
            localSubSummary.id to ThreadListItemMetadata(
                threadId = localSubSummary.id,
                environmentId = "env-hub",
                isSubagent = true,
                directParentThreadId = "thr_root",
                status = ThreadListStatus.WORKING,
            ),
            remoteTaskSummary.id to ThreadListItemMetadata(
                threadId = remoteTaskSummary.id,
                environmentId = "env-linux",
                launchedByThreadId = "thr_root",
                launchedByEnvironmentId = "env-hub",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                isRemoteDelegatedChild = true,
                isRemoteMachine = true,
                remoteMachineName = "Linux Box",
                status = ThreadListStatus.WORKING,
            ),
            launchedThreadSummary.id to ThreadListItemMetadata(
                threadId = launchedThreadSummary.id,
                environmentId = "env-hub",
                launchedByThreadId = "thr_root",
                launchedByEnvironmentId = "env-hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
                status = ThreadListStatus.READY,
            ),
            sideChatSummary.id to ThreadListItemMetadata(
                threadId = sideChatSummary.id,
                environmentId = "env-hub",
                sideChatOfThreadId = "thr_root",
                isSideChat = true,
            ),
        )

        val sections = projectThreadAgentsSheetSections(
            parentRef = parentRef,
            snapshot = snapshot,
            workspace = workspace,
            metadata = metadata,
        )

        // Subagents section has native + deduped local + active remote delegated task (3 total), never side chat or launched subthreads
        assertEquals(3, sections.subagents.size)
        assertTrue(sections.subagents.all { it.childKind == ThreadChildKind.SUBAGENT })
        val nativeEntry = sections.subagents.first { it.id == "sa-native" }
        assertTrue(nativeEntry.isProviderNative)
        assertNull(nativeEntry.childThreadId)
        val remoteEntry = sections.subagents.first { it.childThreadId == "thr_remote_task" }
        assertEquals("Linux Box", remoteEntry.remoteHost)
        assertEquals("env-linux", remoteEntry.childEnvironmentId)

        // Launched subthreads NEVER appear in ThreadAgentsSheetSections (RN threadSubagents.ts parity)
        assertTrue(sections.subthreads.isEmpty())
        assertFalse(sections.hasBothKinds)
        assertEquals(3, sections.totalCount)
    }

    // ---- 5. TurnThreadCards Wire Parsing, Deduplication & Feed Attachment ----

    @Test
    fun turnThreadCardsParseTaskCreateVsThreadLaunchAndAttachAfterClosingAnswer() {
        // (a) Parse thread_created -> SUBTHREAD
        val threadCreatedObj = JSONObject()
            .put("id", "tc-1")
            .put("type", "thread_created")
            .put("targetThreadId", "thr_child_launch")
            .put("title", "Launched Android Lane")
            .put("targetMachine", JSONObject().put("nodeId", "peer-mac").put("name", "Mac Studio"))
            .put("targetProviderInstanceId", "codex")
            .put("targetModel", "gpt-6")
        val tcTargets = CrossThreadCall.read(threadCreatedObj, "thread_created", "r1")?.targets.orEmpty()
        assertEquals(1, tcTargets.size)
        assertEquals(ThreadChildKind.SUBTHREAD, tcTargets[0].childKind)
        assertEquals(TurnThreadCardVia.LAUNCH, tcTargets[0].via)
        assertEquals("Mac Studio", tcTargets[0].host)
        assertEquals("peer-mac", tcTargets[0].nodeId)

        // (b) Parse dynamic_tool task.create via goat_call wrapper -> SUBAGENT
        val taskCreateObj = JSONObject()
            .put("id", "dt-task-1")
            .put("type", "dynamic_tool")
            .put("status", "completed")
            .put("toolName", "mcp_goat_goat_call")
            .put(
                "input",
                JSONObject()
                    .put("path", "task.create")
                    .put("args", JSONObject().put("title", "Audit Contrast")),
            )
            .put(
                "output",
                JSONObject()
                    .put("status", "ok")
                    .put(
                        "value",
                        JSONObject()
                            .put("threadId", "thr_task_agent")
                            .put("host", "Linux Box")
                            .put("peerNodeId", "peer-linux"),
                    ),
            )
        val taskTargets = CrossThreadCall.read(taskCreateObj, "dynamic_tool", "r1")?.targets.orEmpty()
        assertEquals(1, taskTargets.size)
        assertEquals(ThreadChildKind.SUBAGENT, taskTargets[0].childKind)
        assertEquals("Audit Contrast", taskTargets[0].title)
        assertEquals("Linux Box", taskTargets[0].host)

        // (c) End-to-end: ItemParser -> SourceResolver -> FeedPresenter attaches TurnThreadCards after answer
        val userItem = ThreadFeedItem(
            id = "u-1", kind = ThreadMessageKind.USER, authorLabel = "You",
            body = "Launch work", timestampLabel = "now", runId = "run-1", createdAtEpochMs = 1_000L,
        )
        val parsedLaunch = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = threadCreatedObj, seq = 2L, index = 1, timestampLabel = "now",
            runId = "run-1", tsMs = 1_100L, hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        )!!
        val parsedTask = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = taskCreateObj, seq = 3L, index = 2, timestampLabel = "now",
            runId = "run-1", tsMs = 1_200L, hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        )!!
        val assistantItem = ThreadFeedItem(
            id = "a-1", kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant",
            body = "Started both.", timestampLabel = "now", runId = "run-1", createdAtEpochMs = 1_500L,
        )
        // Snapshot items are newest-first
        val source = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(assistantItem, parsedTask, parsedLaunch, userItem),
            isStreaming = false,
        )
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        val cardRows = rows.filterIsInstance<ThreadFeedRow.TurnThreadCards>()
        assertEquals("TurnThreadCards row must attach after closing answer", 1, cardRows.size)
        val targets = cardRows.single().targets
        assertEquals(2, targets.size)
        assertEquals(ThreadChildKind.SUBTHREAD, targets[0].childKind)
        assertEquals("thr_child_launch", targets[0].threadId)
        assertEquals(ThreadChildKind.SUBAGENT, targets[1].childKind)
        assertEquals("thr_task_agent", targets[1].threadId)

        // (d) Live status + kind refinement from workspace
        val ws = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub", "Direct LAN"),
            activeEnvironmentName = "Hub",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(
                sampleThread(
                    id = HostScopedThreadId.format("peer-linux", "thr_task_agent"),
                    envId = "peer-linux",
                    envName = "Linux Box",
                    title = "Audit Contrast Live",
                    isRunning = true,
                ),
            ),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary("peer-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
            ),
        )
        val presented = resolveTurnThreadCardPresentation(
            target = targets[1],
            workspace = ws,
            metadata = emptyMap(),
            currentEnvironmentId = "env-hub",
        )
        assertEquals("Audit Contrast Live", presented.title)
        assertEquals(ThreadChildKind.SUBAGENT, presented.childKind)
        assertEquals(TurnThreadCardStatus.WORKING, presented.status)
        assertEquals("Linux Box", presented.hostLabel)
        assertNotNull(presented.openTargetId)
    }

    // ---- 6. Light & Dark WCAG 2.2 AA Contrast >= 4.5:1 Across All Palettes ----

    @Test
    fun childKindBadgeColorsMeetWcagAaContrastInLightAndDarkAcrossAllPalettes() {
        val tokenSets = buildList {
            add("StockLight" to GoatTokens.LightColors)
            add("StockDark" to GoatTokens.DarkColors)
            for (paletteId in GoatThemePaletteId.entries) {
                add("${paletteId.id}:light" to GoatThemePalettes.tokensFor(paletteId, darkTheme = false))
                add("${paletteId.id}:dark" to GoatThemePalettes.tokensFor(paletteId, darkTheme = true))
            }
        }
        for ((name, colors) in tokenSets) {
            val subagentColors = resolveThreadChildKindBadgeColors(ThreadChildKind.SUBAGENT, colors)
            val subthreadColors = resolveThreadChildKindBadgeColors(ThreadChildKind.SUBTHREAD, colors)
            val sideChatColors = resolveThreadChildKindBadgeColors(ThreadChildKind.SIDE_CHAT, colors)

            // Distinct visual hues between subagent and subthread
            assertNotEquals("$name: subagent & subthread foregrounds must differ", subagentColors.foreground, subthreadColors.foreground)
            assertNotEquals("$name: subagent & subthread containers must differ", subagentColors.container, subthreadColors.container)

            // WCAG AA >= 4.5:1 for all three badges
            for ((kindName, pair) in listOf(
                "SUBAGENT" to subagentColors,
                "SUBTHREAD" to subthreadColors,
                "SIDE_CHAT" to sideChatColors,
            )) {
                val ratio = contrastRatio(pair.foreground, pair.container)
                assertTrue(
                    "$name/$kindName contrast ratio $ratio must be >= 4.5:1",
                    ratio >= 4.5,
                )
            }
        }
    }

    // ---- 7. Compose UI Surface Verification (Threads List Fold + Agents Sheet + Inline TurnThreadCards) ----

    @Test
    fun composeSurfacesRenderDistinguishableBadgesSectionHeadersAndInlineCards() {
        fun renderAndCollectTexts(content: @androidx.compose.runtime.Composable () -> Unit): List<String> {
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                val activity = controller.get()
                activity.setContent { GoatNativeTheme(darkTheme = false) { content() } }
                ShadowLooper.idleMainLooper()
                val viewRoot = findViewRoot(activity.window.decorView)
                assertNotNull("Compose ViewRootForTest must mount", viewRoot)
                return viewRoot!!.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
                    .flatMap { node ->
                        val list = mutableListOf<String>()
                        node.config.getOrNull(SemanticsProperties.Text)?.forEach { list.add(it.text) }
                        node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { list.add(it) }
                        list
                    }
            } finally {
                controller.pause().stop().destroy()
                ShadowLooper.idleMainLooper()
            }
        }

        val listAndCardsTexts = renderAndCollectTexts {
            Column {
                ThreadChildKindBadge(kind = ThreadChildKind.SUBAGENT)
                ThreadChildKindBadge(kind = ThreadChildKind.SUBTHREAD)
                ThreadChildKindBadge(kind = ThreadChildKind.SIDE_CHAT)
                ProviderNativeReadOnlyBadge()
                ThreadListV2LaunchGroupRow(
                    entry = ThreadListV2Entry.LaunchGroupRow(
                        parentKey = "hub:root",
                        depth = 0,
                        label = "2 subthreads · 1 subagent",
                        states = emptyList(),
                        expanded = false,
                        disabled = false,
                        loaded = 3,
                        kindCounts = LaunchGroupKindCounts(totalCount = 3, subthreadCount = 2, subagentCount = 1),
                    ),
                    onToggle = { _, _ -> },
                )
                TurnThreadCardsView(
                    runId = "run-ui",
                    targets = listOf(
                        TurnThreadCardTarget(
                            threadId = "thr_sub_card",
                            title = "Delegated Audit",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBAGENT,
                            host = "Linux Box",
                        ),
                        TurnThreadCardTarget(
                            threadId = "thr_launch_card",
                            title = "Launched UI Lane",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBTHREAD,
                        ),
                    ),
                    workspaceFlow = null,
                    metadataFlow = null,
                    currentEnvironmentId = "env-hub",
                    onOpenThread = {},
                )
            }
        }
        assertTrue("Expected Subagent badge text, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Subagent") })
        assertTrue("Expected Subthread badge text, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Subthread") })
        assertTrue("Expected Side chat badge text, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Side chat") })
        assertTrue("Expected Read-only native cue, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Read-only") })
        assertTrue("Expected inline TurnThreadCard subagent title, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Delegated Audit") })
        assertTrue("Expected inline TurnThreadCard subthread title, got: $listAndCardsTexts", listAndCardsTexts.any { it.contains("Launched UI Lane") })

        val sheetTexts = renderAndCollectTexts {
            ThreadAgentsSheetContent(
                subagents = listOf(
                    SubagentEntry(
                        id = "sa-1",
                        label = "Audit Worker",
                        runId = "r1",
                        status = SubagentStatus.COMPLETED,
                        startedAtMs = 1_000L,
                        updatedAtMs = 2_000L,
                        childKind = ThreadChildKind.SUBAGENT,
                        isProviderNative = true,
                    ),
                    SubagentEntry(
                        id = "st-1",
                        label = "Follow-up Lane",
                        runId = null,
                        status = SubagentStatus.RUNNING,
                        startedAtMs = 1_500L,
                        updatedAtMs = 2_500L,
                        childThreadId = "thr_st_1",
                        childKind = ThreadChildKind.SUBTHREAD,
                    ),
                ),
                onClose = {},
            )
        }
        assertTrue("Expected Agents title, got: $sheetTexts", sheetTexts.any { it == "Agents" })
        assertTrue("Expected Audit Worker subagent row, got: $sheetTexts", sheetTexts.any { it.contains("Audit Worker") })
        assertFalse("Launched subthreads must not render in ThreadAgentsSheet, got: $sheetTexts", sheetTexts.any { it.contains("Follow-up Lane") })
        assertTrue("Expected provider-native read-only hint, got: $sheetTexts", sheetTexts.any { it.contains("Provider-managed subagent") })
    }

    private fun findViewRoot(view: android.view.View): ViewRootForTest? {
        if (view is ViewRootForTest) return view
        if (view is android.view.ViewGroup) {
            for (i in 0 until view.childCount) {
                findViewRoot(view.getChildAt(i))?.let { return it }
            }
        }
        return null
    }

    private fun sampleThread(
        id: String,
        envId: String = "env-local",
        envName: String = "Local Mac",
        title: String = "Thread $id",
        isRunning: Boolean = false,
        updated: Long = 1_000L,
    ): ThreadSummary = ThreadSummary(
        id = id,
        title = title,
        projectName = "goat",
        environmentName = envName,
        updatedRelativeLabel = "1m",
        environmentId = envId,
        isRunning = isRunning,
        updatedEpochMs = updated,
    )

    private fun contrastRatio(fg: Color, bg: Color): Double {
        val l1 = relativeLuminance(fg)
        val l2 = relativeLuminance(bg)
        val lighter = maxOf(l1, l2)
        val darker = minOf(l1, l2)
        return (lighter + 0.05) / (darker + 0.05)
    }

    private fun relativeLuminance(c: Color): Double {
        fun channel(v: Float): Double = if (v <= 0.03928f) v / 12.92 else ((v + 0.055) / 1.055).pow(2.4)
        return 0.2126 * channel(c.red) + 0.7152 * channel(c.green) + 0.0722 * channel(c.blue)
    }
}
