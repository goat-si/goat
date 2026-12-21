package si.goat.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry
import si.goat.mobile.features.threads.agents.deriveAgentsCapsulePill
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.parseTurnThreadCardTargets
import si.goat.mobile.features.threads.detail.resolveTurnThreadCardPresentation
import si.goat.mobile.navigation.GoatThreadRef

/**
 * C-Gate Round 1 regression proofs for Beta .19 Subagent vs Subthread distinction:
 * - Persisted `outputOmitted: true` + `outputMeta` `TurnThreadCards` recovery
 * - Duplicate `thread_created` work-row & bogus `"Worked"` fold suppression + chronological placement
 * - Floating capsule pill reachability for subthread-only & remote-delegated threads
 * - Newest-first stale-overwrite prevention, remote host resolution, and non-stoppable Stop guard
 * - Ambiguous remote host fail-closed lookup
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19SubagentVsSubthreadRegressionsTest {

    @Test
    fun persistedOmittedDynamicToolRecoversTurnThreadCardsFromOutputMeta() {
        val omittedTask = JSONObject()
            .put("id", "dt-omitted-task")
            .put("type", "dynamic_tool")
            .put("status", "completed")
            .put("toolName", "mcp_goat_goat_call")
            .put("outputOmitted", true)
            .put(
                "input",
                JSONObject()
                    .put("path", "task.create")
                    .put("args", JSONObject().put("title", "Persisted Remote Audit")),
            )
            .put(
                "outputMeta",
                JSONObject()
                    .put("taskId", "thr_omitted_agent")
                    .put("host", "Linux Box")
                    .put("peerNodeId", "peer-linux"),
            )

        val targets = parseTurnThreadCardTargets(omittedTask, "dynamic_tool")
        assertEquals(1, targets.size)
        assertEquals("thr_omitted_agent", targets[0].threadId)
        assertEquals(ThreadChildKind.SUBAGENT, targets[0].childKind)
        assertEquals("Persisted Remote Audit", targets[0].title)
        assertEquals("Linux Box", targets[0].host)
        assertEquals("peer-linux", targets[0].nodeId)
        assertTrue(targets[0].placed)

        val omittedMany = JSONObject()
            .put("id", "dt-omitted-many")
            .put("type", "dynamic_tool")
            .put("status", "completed")
            .put("toolName", "create_threads")
            .put("outputOmitted", true)
            .put(
                "outputMeta",
                JSONObject().put(
                    "threads",
                    JSONArray()
                        .put(JSONObject().put("threadId", "thr_m1").put("title", "Lane 1"))
                        .put(JSONObject().put("threadId", "thr_m2").put("title", "Lane 2")),
                ),
            )
        val manyTargets = parseTurnThreadCardTargets(omittedMany, "dynamic_tool")
        assertEquals(listOf("thr_m1", "thr_m2"), manyTargets.map { it.threadId })
        assertTrue(manyTargets.all { it.childKind == ThreadChildKind.SUBTHREAD })
    }

    @Test
    fun threadCreatedWorkRowAndBogusWorkedFoldSuppressedAndMultiTurnCardsStayChronological() {
        val u1 = ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Start lane 1", "now", runId = "run-1", createdAtEpochMs = 1_000L)
        val tc1 = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = JSONObject()
                .put("id", "tc-1")
                .put("type", "thread_created")
                .put("targetThreadId", "thr_lane_1")
                .put("title", "Lane 1"),
            seq = 2L, index = 1, timestampLabel = "now", runId = "run-1", tsMs = 1_100L,
            hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        )!!
        val u2 = ThreadFeedItem("u2", ThreadMessageKind.USER, "You", "Now reply", "now", runId = "run-2", createdAtEpochMs = 2_000L)
        val tc2 = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = JSONObject()
                .put("id", "tc-2")
                .put("type", "thread_created")
                .put("targetThreadId", "thr_lane_2")
                .put("title", "Lane 2"),
            seq = 4L, index = 3, timestampLabel = "now", runId = "run-2", tsMs = 2_100L,
            hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        )!!
        val a2 = ThreadFeedItem("a2", ThreadMessageKind.ASSISTANT, "Assistant", "Launched lane 2.", "now", runId = "run-2", createdAtEpochMs = 2_500L)

        // Newest-first snapshot
        val source = ThreadFeedSourceResolver.resolve(
            feed = null,
            items = listOf(a2, tc2, u2, tc1, u1),
            isStreaming = false,
        )
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())

        // No duplicate raw "Started thread ..." WorkRow or bogus "Worked" RunFold for lone thread_created
        val rawThreadCreatedRows = rows.filterIsInstance<ThreadFeedRow.WorkRow>()
            .filter { it.activity.kind == ThreadFeedItemKind.THREAD_CREATED }
        assertTrue("Covered thread_created WorkRows must be suppressed, got: $rawThreadCreatedRows", rawThreadCreatedRows.isEmpty())
        assertTrue("Lone thread_created must not create a bogus RunFold", rows.filterIsInstance<ThreadFeedRow.RunFold>().isEmpty())

        // Run 1's TurnThreadCards appears BEFORE Run 2's user prompt u2 (chronological order!)
        val idxCards1 = rows.indexOfFirst { it is ThreadFeedRow.TurnThreadCards && it.runId == "run-1" }
        val idxU2 = rows.indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == "u2" }
        val idxA2 = rows.indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == "a2" }
        val idxCards2 = rows.indexOfFirst { it is ThreadFeedRow.TurnThreadCards && it.runId == "run-2" }
        assertTrue("run-1 TurnThreadCards must precede u2: cards1=$idxCards1 u2=$idxU2", idxCards1 in 0 until idxU2)
        assertTrue("run-2 TurnThreadCards must follow a2: a2=$idxA2 cards2=$idxCards2", idxCards2 > idxA2)
    }

    @Test
    fun agentsSheetProjectionPreventsStaleOverwriteResolvesRemoteHostGuardsStopAndDrivesCapsulePill() {
        val parentRef = GoatThreadRef("env-hub", "thr_root")
        val hosts = listOf(
            HostConnectionSummary("env-hub", "Hub Mac", ConnectionRouteKind.DIRECT_LAN, "local", isActive = true, isOnline = true),
            HostConnectionSummary("env-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
        )
        val snapshot = ThreadDetailSnapshot(
            threadId = HostScopedThreadId.format("env-hub", "thr_root"),
            title = "Root",
            environmentName = "Hub Mac",
            modelLabel = "gpt-6",
            isStreaming = false,
            // Newest-first: COMPLETED update (ts=5000) precedes older RUNNING item (ts=1000) for same child!
            items = listOf(
                ThreadFeedItem(
                    id = "item-new",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "Remote Worker",
                    body = "",
                    timestampLabel = "now",
                    runId = "r1",
                    createdAtEpochMs = 5_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-rem",
                        title = "Remote Worker",
                        status = SubagentRunStatus.COMPLETED,
                        startedAtEpochMs = 1_000L,
                        completedAtEpochMs = 5_000L,
                        childThreadId = "thr_rem_child",
                        remoteHost = "Linux Box",
                    ),
                ),
                ThreadFeedItem(
                    id = "item-old",
                    kind = ThreadMessageKind.SUBAGENT,
                    authorLabel = "Remote Worker",
                    body = "",
                    timestampLabel = "now",
                    runId = "r1",
                    createdAtEpochMs = 1_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-rem",
                        title = "Remote Worker",
                        status = SubagentRunStatus.RUNNING,
                        startedAtEpochMs = 1_000L,
                        childThreadId = "thr_rem_child",
                        remoteHost = "Linux Box",
                    ),
                ),
            ),
        )
        val launchedChild = ThreadSummary(
            id = HostScopedThreadId.format("env-hub", "thr_launched_only"),
            title = "Launched Subthread",
            projectName = "goat",
            environmentName = "Hub Mac",
            updatedRelativeLabel = "1m",
            environmentId = "env-hub",
            isRunning = true,
            updatedEpochMs = 6_000L,
        )
        val workspace = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub Mac", "Direct LAN"),
            activeEnvironmentName = "Hub Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(launchedChild),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )
        val metadata = mapOf(
            launchedChild.id to ThreadListItemMetadata(
                threadId = launchedChild.id,
                environmentId = "env-hub",
                launchedByThreadId = "thr_root",
                launchedByEnvironmentId = "env-hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
                status = ThreadListStatus.WORKING,
            ),
        )

        val sections = projectThreadAgentsSheetSections(parentRef, snapshot, workspace, metadata)
        val remEntry = sections.subagents.single()
        assertEquals("Newer COMPLETED item must win over older RUNNING item", SubagentStatus.COMPLETED, remEntry.status)
        assertEquals(1_000L, remEntry.startedAtMs)
        assertEquals("Remote subagent host must resolve to env-linux", "env-linux", remEntry.childEnvironmentId)

        // Subthread-only thread still gets a live capsule pill!
        val subthreadOnlySections = projectThreadAgentsSheetSections(parentRef, snapshot = null, workspace = workspace, metadata = metadata)
        assertEquals(0, subthreadOnlySections.subagents.size)
        assertEquals(1, subthreadOnlySections.subthreads.size)
        val capsule = deriveAgentsCapsulePill(subthreadOnlySections)
        assertNotNull("Subthread-only thread must surface floating capsule to reach ThreadAgentsSheet", capsule)
        assertEquals("1/1", capsule!!.label)

        // Non-stoppable provider-native active agent must never show a broken Stop button
        val nativeActive = SubagentEntry(
            id = "sa-native-live", label = "Native Live", runId = "r1", status = SubagentStatus.RUNNING,
            startedAtMs = 1_000L, updatedAtMs = 2_000L, isProviderNative = true, childThreadId = null,
        )
        val unresolvedRemoteActive = SubagentEntry(
            id = "sa-rem-live", label = "Unresolved Remote", runId = "r1", status = SubagentStatus.RUNNING,
            startedAtMs = 1_000L, updatedAtMs = 2_000L, childThreadId = "thr_x", remoteHost = "Unknown Box", childEnvironmentId = null,
        )
        val stoppableSubthread = subthreadOnlySections.subthreads.single()
        assertFalse(canStopAgentSheetEntry(nativeActive))
        assertFalse(canStopAgentSheetEntry(unresolvedRemoteActive))
        assertTrue(canStopAgentSheetEntry(stoppableSubthread))
    }

    @Test
    fun ambiguousRemoteHostFailsClosedOnTurnThreadCardLookup() {
        val ambiguousWs = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub", "Direct LAN"),
            activeEnvironmentName = "Hub",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary("env-a", "Build Box", ConnectionRouteKind.PEN_RELAY, "pen-a", isActive = false, isOnline = true),
                HostConnectionSummary("env-b", "Build Box", ConnectionRouteKind.PEN_RELAY, "pen-b", isActive = false, isOnline = true),
            ),
        )
        val presented = resolveTurnThreadCardPresentation(
            target = TurnThreadCardTarget(
                threadId = "thr_ambig",
                title = "Ambiguous Remote",
                via = TurnThreadCardVia.LAUNCH,
                childKind = ThreadChildKind.SUBTHREAD,
                host = "Build Box",
                nodeId = null,
            ),
            workspace = ambiguousWs,
            metadata = emptyMap(),
            currentEnvironmentId = "env-hub",
        )
        assertNull("Ambiguous host name must fail closed with null openTargetId", presented.openTargetId)
    }
}
