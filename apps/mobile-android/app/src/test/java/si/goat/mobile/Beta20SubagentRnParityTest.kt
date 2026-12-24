package si.goat.mobile

import android.content.res.Configuration
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.RustTurnThreadItemInput
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.LaunchGroupKindCounts
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.ThreadAgentsSheetContent
import si.goat.mobile.features.threads.agents.deriveAgentsCapsulePill
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.threads.detail.ThreadFeedPresentationRow
import si.goat.mobile.features.threads.detail.ThreadSubagentGroup
import si.goat.mobile.features.threads.detail.ThreadSubagentGroupView
import si.goat.mobile.features.threads.detail.CrossThreadCall
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.TurnThreadCardsView
import si.goat.mobile.features.threads.detail.deriveThreadSubagentPill
import si.goat.mobile.features.threads.formatLaunchGroupSummary
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Beta .20 P0 RN-parity proofs (JUN 21-host real-data feedback + Screenshot 4 inline addendum):
 * 1. Home Threads List strictly excludes subagents (using them only as invisible owner-chain bridges)
 *    and formats fold pills with pure RN `launchGroupSummaryText` (EN/KO) — zero subagent counts or badges.
 * 2. Thread Detail floating capsule & `ThreadAgentsSheet` strictly follow RN `deriveThreadTurnSubagents`
 *    + `resolveSubagentPillSegment`: subagents only (never launched subthreads, never historical dump `1/419`),
 *    titled "Agents" / "에이전트".
 * 3. Inline `TurnThreadCardsView`, `ThreadSubagentGroupView`, and `ThreadWorkLogRows` match RN/Web 1:1
 *    with ZERO `ThreadChildKindBadge` ("Subthread" / "하위 스레드" / "Subagent" / "서브에이전트") pills.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20SubagentRnParityTest {

    // ---- 1. Home Threads List: Strict Subagent Exclusion + Invisible Owner-Chain Bridge ----

    @Test
    fun homeThreadsListStrictlyExcludesSubagentsAndBridgesLaunchedChildrenThroughSubagentChain() {
        val root = sampleThread("thr_root", envId = "hub", updated = 500)
        // Local wire subagents: kind="worker" with card.parent, explicit lineage="subagent", and local delegate_task.
        val workerSubagent = sampleThread("thr_sub_worker", envId = "hub", updated = 495, isRunning = true)
        val nestedSubagent = sampleThread("thr_sub_nested", envId = "hub", updated = 490)
        val localDelegate = sampleThread("thr_sub_delegate", envId = "hub", updated = 488)
        // Launched thread started BY the nested subagent (should bridge up to thr_root!).
        val launchedBySubagent = sampleThread("thr_launched_via_sub", envId = "hub", updated = 485, isRunning = true)
        val directLaunched = sampleThread("thr_launched_direct", envId = "hub", updated = 480)

        val meta = mapOf(
            root.id to ThreadListItemMetadata(root.id, "hub"),
            workerSubagent.id to ThreadListItemMetadata(
                threadId = workerSubagent.id,
                environmentId = "hub",
                isWorkerKind = true,
                directParentThreadId = root.id,
                launchedByThreadId = root.id,
                launchedByEnvironmentId = "hub",
                status = ThreadListStatus.WORKING,
            ),
            nestedSubagent.id to ThreadListItemMetadata(
                threadId = nestedSubagent.id,
                environmentId = "hub",
                lineageRelationship = "subagent",
                directParentThreadId = workerSubagent.id,
                launchedByThreadId = workerSubagent.id,
                launchedByEnvironmentId = "hub",
            ),
            localDelegate.id to ThreadListItemMetadata(
                threadId = localDelegate.id,
                environmentId = "hub",
                launchedByThreadId = root.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                isRemoteDelegatedChild = false,
            ),
            launchedBySubagent.id to ThreadListItemMetadata(
                threadId = launchedBySubagent.id,
                environmentId = "hub",
                launchedByThreadId = nestedSubagent.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
                status = ThreadListStatus.WORKING,
            ),
            directLaunched.id to ThreadListItemMetadata(
                threadId = directLaunched.id,
                environmentId = "hub",
                launchedByThreadId = root.id,
                launchedByEnvironmentId = "hub",
                launchedByKind = "launch",
                launchedByVia = "thread_launch",
                status = ThreadListStatus.APPROVAL,
            ),
        )

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(root, workerSubagent, nestedSubagent, localDelegate, launchedBySubagent, directLaunched),
                metadataByThreadId = meta,
                launchGroupsExpanded = mapOf("hub:${root.id}" to true),
            ),
        )

        val visibleIds = result.visibleThreads.map { it.id }.toSet()
        assertFalse("Worker subagent with parent must NEVER appear in Threads List", workerSubagent.id in visibleIds)
        assertFalse("Lineage subagent must NEVER appear in Threads List", nestedSubagent.id in visibleIds)
        assertFalse("Local delegate_task subagent must NEVER appear in Threads List", localDelegate.id in visibleIds)
        assertTrue("Root thread must appear", root.id in visibleIds)
        assertTrue("Thread launched by hidden subagent must bridge up to root", launchedBySubagent.id in visibleIds)
        assertTrue("Direct launched thread must fold under root", directLaunched.id in visibleIds)

        val threadRows = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
        val childRows = threadRows.filter { it.depth == 1 }
        assertEquals(setOf(launchedBySubagent.id, directLaunched.id), childRows.map { it.thread.id }.toSet())
        assertTrue("Home Threads List rows must NEVER render childKind badges", threadRows.all { it.childKind == null })

        val group = result.entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertEquals(2, group.kindCounts.totalCount)
        assertEquals(0, group.kindCounts.subagentCount)
        assertEquals("2 threads · 1 running · 1 needs you", group.label)

        // Search must also strictly exclude subagents.
        val searchResult = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(root, workerSubagent, nestedSubagent, localDelegate, directLaunched),
                metadataByThreadId = meta,
                searchQuery = "Thread thr_",
            ),
        )
        val searchIds = searchResult.visibleThreads.map { it.id }.toSet()
        assertFalse(workerSubagent.id in searchIds)
        assertFalse(nestedSubagent.id in searchIds)
        assertFalse(localDelegate.id in searchIds)
    }

    // ---- 2. Home Threads List: Pure RN `launchGroupSummaryText` Formatting (EN & KO) ----

    @Test
    fun formatLaunchGroupSummaryMatchesPureRnLaunchGroupSummaryTextInEnAndKo() {
        assertEquals("1 thread", formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 1), Locale.US))
        assertEquals(
            "3 threads · 1 running · 1 needs you",
            formatLaunchGroupSummary(
                LaunchGroupKindCounts(totalCount = 3, subthreadCount = 2, subagentCount = 1, workingCount = 1, attentionCount = 1),
                Locale.US,
            ),
        )
        assertEquals(
            "5 threads · 2 running · 2 need you",
            formatLaunchGroupSummary(
                LaunchGroupKindCounts(totalCount = 5, subthreadCount = 3, subagentCount = 2, workingCount = 2, attentionCount = 2),
                Locale.US,
            ),
        )
        assertEquals(
            "스레드 1",
            formatLaunchGroupSummary(LaunchGroupKindCounts(totalCount = 1), Locale.KOREA),
        )
        assertEquals(
            "스레드 3 · 1개 실행 중 · 1건 확인 필요",
            formatLaunchGroupSummary(
                LaunchGroupKindCounts(totalCount = 3, subthreadCount = 2, subagentCount = 1, workingCount = 1, attentionCount = 1),
                Locale.KOREA,
            ),
        )
        val en = formatLaunchGroupSummary(
            LaunchGroupKindCounts(totalCount = 4, subthreadCount = 2, subagentCount = 2, workingCount = 1, attentionCount = 1),
            Locale.US,
        )
        val ko = formatLaunchGroupSummary(
            LaunchGroupKindCounts(totalCount = 4, subthreadCount = 2, subagentCount = 2, workingCount = 1, attentionCount = 1),
            Locale.KOREA,
        )
        assertFalse("EN fold summary must never mention subthread/subagent: $en", en.contains("subthread", true) || en.contains("subagent", true))
        assertFalse("KO fold summary must never mention 하위 스레드/서브에이전트: $ko", ko.contains("하위 스레드") || ko.contains("서브에이전트"))
    }

    // ---- 3. Floating Capsule & ThreadAgentsSheet: Strict RN `deriveThreadTurnSubagents` (No 1/419 Dump!) ----

    @Test
    fun capsuleAndAgentsSheetIncludeOnlyTurnAndLiveSubagentsNeverLaunchedSubthreadsOrHistoricalDump() {
        val parentRef = GoatThreadRef("env-hub", "thr_root")
        val launchedThreads = (1..20).map { i ->
            sampleThread(HostScopedThreadId.format("env-hub", "thr_launch_$i"), envId = "env-hub", updated = 100L + i)
        }
        val historicalFinishedSubagents = (1..15).map { i ->
            sampleThread(HostScopedThreadId.format("env-hub", "thr_old_sub_$i"), envId = "env-hub", updated = 200L + i)
        }
        val activeTurnSubagent = sampleThread(
            HostScopedThreadId.format("env-linux", "thr_live_sub"),
            envId = "env-linux",
            envName = "Linux Box",
            title = "Live Remote Subagent",
            isRunning = true,
            updated = 9_000L,
        )
        val workspace = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub Mac", "Direct LAN"),
            activeEnvironmentName = "Hub Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = launchedThreads + historicalFinishedSubagents + activeTurnSubagent,
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary("env-hub", "Hub Mac", ConnectionRouteKind.DIRECT_LAN, "local", isActive = true, isOnline = true),
                HostConnectionSummary("env-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
            ),
        )
        val metadata = buildMap {
            launchedThreads.forEach { t ->
                put(
                    t.id,
                    ThreadListItemMetadata(
                        threadId = t.id,
                        environmentId = "env-hub",
                        launchedByThreadId = "thr_root",
                        launchedByEnvironmentId = "env-hub",
                        launchedByKind = "launch",
                        launchedByVia = "thread_launch",
                    ),
                )
            }
            historicalFinishedSubagents.forEach { t ->
                put(
                    t.id,
                    ThreadListItemMetadata(
                        threadId = t.id,
                        environmentId = "env-hub",
                        isSubagent = true,
                        directParentThreadId = "thr_root",
                        status = ThreadListStatus.READY,
                    ),
                )
            }
            put(
                activeTurnSubagent.id,
                ThreadListItemMetadata(
                    threadId = activeTurnSubagent.id,
                    environmentId = "env-linux",
                    launchedByThreadId = "thr_root",
                    launchedByEnvironmentId = "env-hub",
                    launchedByKind = "launch",
                    launchedByVia = "delegate_task",
                    isRemoteDelegatedChild = true,
                    remoteMachineName = "Linux Box",
                    status = ThreadListStatus.WORKING,
                ),
            )
        }

        // Snapshot has an older finished turn (run-1 with 2 finished subagents) and an active current turn (run-2).
        val snapshot = ThreadDetailSnapshot(
            threadId = HostScopedThreadId.format("env-hub", "thr_root"),
            title = "Coordinator",
            environmentName = "Hub Mac",
            modelLabel = "gpt-6",
            isStreaming = true,
            runBoundaries = listOf(
                ThreadRunBoundary("run-1", startedAtEpochMs = 1_000L, finishedAtEpochMs = 2_000L),
                ThreadRunBoundary("run-2", startedAtEpochMs = 8_000L, finishedAtEpochMs = null),
            ),
            items = listOf(
                ThreadFeedItem("u2", ThreadMessageKind.USER, "You", "Next turn", "now", runId = "run-2", createdAtEpochMs = 8_000L),
                ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Done", "now", runId = "run-1", createdAtEpochMs = 2_000L),
                ThreadFeedItem(
                    id = "s-old-2", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old B", body = "",
                    timestampLabel = "1m", runId = "run-1", createdAtEpochMs = 1_500L,
                    subagent = SubagentCallPayload("sa-old-2", "Old B", SubagentRunStatus.COMPLETED, startedAtEpochMs = 1_200L, completedAtEpochMs = 1_500L),
                ),
                ThreadFeedItem(
                    id = "s-old-1", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old A", body = "",
                    timestampLabel = "1m", runId = "run-1", createdAtEpochMs = 1_400L,
                    subagent = SubagentCallPayload("sa-old-1", "Old A", SubagentRunStatus.COMPLETED, startedAtEpochMs = 1_100L, completedAtEpochMs = 1_400L),
                ),
                ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "First turn", "1m", runId = "run-1", createdAtEpochMs = 1_000L),
            ),
        )

        val sections = projectThreadAgentsSheetSections(parentRef, snapshot, workspace, metadata)
        assertTrue("Launched subthreads MUST NEVER appear in ThreadAgentsSheetSections", sections.subthreads.isEmpty())
        assertEquals("Only the 1 live subagent must appear (never 20 subthreads or 17 historical finished subagents)", 1, sections.subagents.size)
        assertEquals("thr_live_sub", sections.subagents.single().childThreadId)

        val pill = deriveAgentsCapsulePill(sections)
        assertNotNull(pill)
        assertEquals("1/1", pill!!.label)
        assertEquals("1 of 1 agent working", pill.accessibilityLabel)

        // Subthread-only workspace (no subagents) produces ZERO entries and null capsule pill!
        val launchedOnlyWs = workspace.copy(threads = launchedThreads)
        val launchedOnlySections = projectThreadAgentsSheetSections(parentRef, snapshot = null, workspace = launchedOnlyWs, metadata = metadata)
        assertTrue(launchedOnlySections.subagents.isEmpty())
        assertTrue(launchedOnlySections.subthreads.isEmpty())
        assertNull("Subthread-only thread MUST NOT show floating agents capsule", deriveAgentsCapsulePill(launchedOnlySections))
    }

    @Test
    fun laterAgentlessTurnHidesFinishedSubagentsPillWhileWorkflowAndDeduplicationMatchRn() {
        // run-1 had 2 finished subagents (one with duplicate RUNNING->COMPLETED items); run-2 ran later with NO subagents.
        val itemsWithLaterTurn = listOf(
            ThreadFeedItem("a2", ThreadMessageKind.ASSISTANT, "Assistant", "Turn 2 reply", "now", runId = "run-2", createdAtEpochMs = 5_000L),
            ThreadFeedItem("u2", ThreadMessageKind.USER, "You", "Follow-up", "now", runId = "run-2", createdAtEpochMs = 4_000L),
            ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "Assistant", "Turn 1 reply", "1m", runId = "run-1", createdAtEpochMs = 3_000L),
            ThreadFeedItem(
                id = "s1-done", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Audit", body = "",
                timestampLabel = "1m", runId = "run-1", createdAtEpochMs = 2_500L,
                subagent = SubagentCallPayload("sa-1", "Audit", SubagentRunStatus.COMPLETED, startedAtEpochMs = 1_500L, completedAtEpochMs = 2_500L),
            ),
            ThreadFeedItem(
                id = "s1-start", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Audit", body = "",
                timestampLabel = "1m", runId = "run-1", createdAtEpochMs = 1_500L,
                subagent = SubagentCallPayload("sa-1", "Audit", SubagentRunStatus.RUNNING, startedAtEpochMs = 1_500L),
            ),
            ThreadFeedItem("u1", ThreadMessageKind.USER, "You", "Start", "1m", runId = "run-1", createdAtEpochMs = 1_000L),
        )
        assertNull(
            "Later agentless turn must hide finished subagents pill (RN threadSubagents.ts:103)",
            deriveThreadSubagentPill(itemsWithLaterTurn),
        )

        // Same run-1 without run-2: duplicate RUNNING+COMPLETED for sa-1 deduplicates to "1 done" (NOT "1/2").
        val itemsRun1Only = itemsWithLaterTurn.drop(2)
        val run1Pill = deriveThreadSubagentPill(itemsRun1Only)
        assertNotNull(run1Pill)
        assertEquals("1 done", run1Pill!!.label)
        assertEquals("1 agent done", run1Pill.accessibilityLabel)

        // Workflow agent in run-1 stays reachable even after run-2 completes!
        val itemsWithWorkflow = itemsWithLaterTurn.map { item ->
            if (item.id == "s1-done") {
                item.copy(subagent = item.subagent?.copy(workflow = "deploy-workflow"))
            } else {
                item
            }
        }
        val wfPill = deriveThreadSubagentPill(itemsWithWorkflow)
        assertNotNull("Workflow subagent must stay reachable after later turns", wfPill)
        assertEquals("1 done", wfPill!!.label)
    }

    // ---- 4. Compose Surfaces: ThreadAgentsSheet Title + Zero Inline Kind Badge Pills ----

    @Test
    fun agentsSheetAndInlineCardsRenderRnParityWithoutSubthreadOrSubagentBadgePills() {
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

        // (a) ThreadAgentsSheet: title "Agents", shows ONLY subagents, drops any SUBTHREAD, zero kind badges/section headers.
        val sheetTexts = renderAndCollectTexts {
            ThreadAgentsSheetContent(
                subagents = listOf(
                    SubagentEntry(
                        id = "sa-1", label = "Audit Worker", runId = "r1",
                        status = SubagentStatus.COMPLETED, startedAtMs = 1_000L, updatedAtMs = 2_000L,
                        childKind = ThreadChildKind.SUBAGENT, isProviderNative = true,
                    ),
                    SubagentEntry(
                        id = "st-leak", label = "Leaked Subthread", runId = null,
                        status = SubagentStatus.RUNNING, startedAtMs = 1_500L, updatedAtMs = 2_500L,
                        childThreadId = "thr_st_1", childKind = ThreadChildKind.SUBTHREAD,
                    ),
                ),
                onClose = {},
            )
        }
        assertTrue("Sheet title must be 'Agents', got: $sheetTexts", sheetTexts.any { it == "Agents" })
        assertTrue("Subagent row must render", sheetTexts.any { it.contains("Audit Worker") })
        assertFalse("Launched subthread MUST NOT render in ThreadAgentsSheet: $sheetTexts", sheetTexts.any { it.contains("Leaked Subthread") })
        assertFalse("Must NOT render Subthreads section: $sheetTexts", sheetTexts.any { it.contains("Subthread") })
        assertFalse("Must NOT render redundant Subagent kind badge pill: $sheetTexts", sheetTexts.any { it == "Subagent" })

        // (b) Inline TurnThreadCardsView + ThreadSubagentGroupView + ThreadWorkLogRows: ZERO ThreadChildKindBadge pills!
        val inlineTexts = renderAndCollectTexts {
            Column {
                TurnThreadCardsView(
                    runId = "run-inline",
                    targets = listOf(
                        TurnThreadCardTarget(
                            threadId = "thr_launch_inline",
                            title = "Launched UI Lane",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBTHREAD,
                        ),
                        TurnThreadCardTarget(
                            threadId = "thr_task_inline",
                            title = "Delegated Audit",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBAGENT,
                        ),
                    ),
                    workspaceFlow = null,
                    metadataFlow = null,
                    currentEnvironmentId = "env-hub",
                    onOpenThread = {},
                )
                ThreadSubagentGroupView(
                    row = ThreadFeedPresentationRow.SubagentGroup(
                        groupId = "sg-1",
                        subagents = listOf(
                            SubagentCallPayload("sa-a", "Inspector A", SubagentRunStatus.COMPLETED, providerId = "codex", modelLabel = "gpt-6"),
                            SubagentCallPayload("sa-b", "Inspector B", SubagentRunStatus.RUNNING, providerId = "claude", modelLabel = "sonnet"),
                        ),
                        expanded = true,
                    ),
                    onToggleExpanded = {},
                )
                ThreadSubagentGroup(
                    subagents = listOf(
                        ThreadFeedSubagent("wl-1", "WorkLog Agent", ThreadFeedSubagentStatus.COMPLETED, "Completed", "codex", "Done", null),
                    ),
                    statusSummary = "1 done",
                    expanded = true,
                    onToggle = {},
                    onOpenChild = null,
                )
            }
        }
        assertTrue(inlineTexts.any { it.contains("Launched UI Lane") })
        assertTrue(inlineTexts.any { it.contains("Delegated Audit") })
        assertTrue(inlineTexts.any { it.contains("2 subagents") })
        assertTrue(inlineTexts.any { it.contains("Inspector A") })
        assertTrue(inlineTexts.any { it.contains("WorkLog Agent") })
        assertFalse("Inline surfaces MUST NOT render 'Subthread' badge pill: $inlineTexts", inlineTexts.any { it == "Subthread" })
        assertFalse("Inline surfaces MUST NOT render 'Subagent' badge pill: $inlineTexts", inlineTexts.any { it == "Subagent" })

        // (c) Korean title is strictly "에이전트" and empty state is agents-only.
        val koController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = koController.get()
            val koConfig = Configuration(activity.resources.configuration).apply { setLocale(Locale.KOREA) }
            val koCtx = activity.createConfigurationContext(koConfig)
            assertEquals("에이전트", koCtx.getString(R.string.thread_agents_sheet_title))
            assertEquals("에이전트", koCtx.getString(R.string.thread_agents_sheet_title_agents_only))
            assertFalse(koCtx.getString(R.string.thread_agents_sheet_empty).contains("하위 스레드"))
        } finally {
            koController.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    // ---- 5. C-Gate R1 Regressions (P1-1, P1-2, P1-3, P2-1, P3-1) ----

    @Test
    fun cGateR1KeySwitchCoalescingQueuedRunsPaginatedOrderTitlePreservationAndUnplacedRemoteTargets() {
        val parentRef = GoatThreadRef("env-hub", "thr_root")
        val hosts = listOf(
            HostConnectionSummary("env-hub", "Hub Mac", ConnectionRouteKind.DIRECT_LAN, "local", isActive = true, isOnline = true),
            HostConnectionSummary("env-linux", "Linux Box", ConnectionRouteKind.PEN_RELAY, "pen", isActive = false, isOnline = true),
        )

        // P1-1 + P1-3 + P2-1:
        // (a) sa-switch arrives first as RUNNING with childThreadId=null, then COMPLETED with childThreadId="thr_sub_1"
        //     -> MUST coalesce into 1 entry ("1 done"), never duplicate or crash ThreadAgentsSheetContent LazyColumn!
        // (b) Workspace card for thr_sub_1 has blank title and later updatedEpochMs=9_000L
        //     -> MUST keep real turn title "Inspect the demo" (never clobber with "Subagent") and merge updatedAtMs=9_000L!
        // (c) Persisted unplaced remote task.create target (nodeId=null, host=null) in current run-2 matches remote card!
        val blankTitleCard = sampleThread(
            id = HostScopedThreadId.format("env-hub", "thr_sub_1"),
            envId = "env-hub",
            title = "   ",
            updated = 9_000L,
        )
        val finishedRemoteTaskCard = sampleThread(
            id = HostScopedThreadId.format("env-linux", "thr_remote_persisted"),
            envId = "env-linux",
            envName = "Linux Box",
            title = "Persisted Remote Audit",
            isRunning = false,
            updated = 8_500L,
        )
        val ws = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-hub", "Hub Mac", "Direct LAN"),
            activeEnvironmentName = "Hub Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(blankTitleCard, finishedRemoteTaskCard),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )
        val meta = mapOf(
            blankTitleCard.id to ThreadListItemMetadata(
                threadId = blankTitleCard.id,
                environmentId = "env-hub",
                isSubagent = true,
                directParentThreadId = "thr_root",
                status = ThreadListStatus.READY,
            ),
            finishedRemoteTaskCard.id to ThreadListItemMetadata(
                threadId = finishedRemoteTaskCard.id,
                environmentId = "env-linux",
                launchedByThreadId = "thr_root",
                launchedByEnvironmentId = "env-hub",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                isRemoteDelegatedChild = true,
                remoteMachineName = "Linux Box",
                status = ThreadListStatus.READY,
            ),
        )
        // P1-2: Paginated items have older item-only run-1 (t=1000) + newer boundary run-2 (t=8000) +
        // queued unstarted boundary run-3 (startedAtEpochMs=null, no items)!
        val snapshot = ThreadDetailSnapshot(
            threadId = HostScopedThreadId.format("env-hub", "thr_root"),
            title = "Coordinator",
            environmentName = "Hub Mac",
            modelLabel = "gpt-6",
            isStreaming = false,
            runBoundaries = listOf(
                ThreadRunBoundary("run-2", startedAtEpochMs = 8_000L, finishedAtEpochMs = 9_000L),
                ThreadRunBoundary("run-3-queued", startedAtEpochMs = null, finishedAtEpochMs = null),
            ),
            items = listOf(
                // run-2: key-switched subagent + unplaced remote task.create card target
                ThreadFeedItem(
                    id = "task-unplaced", kind = ThreadMessageKind.TOOL, authorLabel = "task.create", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_300L,
                    crossThreadCall = CrossThreadCall(RustTurnThreadItemInput(itemId = "call", itemType = "dynamic_tool", outputOmitted = false), listOf(
                        TurnThreadCardTarget(
                            threadId = "thr_remote_persisted",
                            title = "Persisted Remote Audit",
                            via = TurnThreadCardVia.LAUNCH,
                            childKind = ThreadChildKind.SUBAGENT,
                            host = null,
                            nodeId = null,
                        ),
                    )),
                ),
                ThreadFeedItem(
                    id = "s2-done", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Inspect the demo", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_600L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-switch",
                        title = "Inspect the demo",
                        status = SubagentRunStatus.COMPLETED,
                        startedAtEpochMs = 8_100L,
                        completedAtEpochMs = 8_600L,
                        childThreadId = "thr_sub_1",
                    ),
                ),
                ThreadFeedItem(
                    id = "s2-start", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Inspect the demo", body = "",
                    timestampLabel = "now", runId = "run-2", createdAtEpochMs = 8_100L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-switch",
                        title = "Inspect the demo",
                        status = SubagentRunStatus.RUNNING,
                        startedAtEpochMs = 8_100L,
                        childThreadId = null,
                    ),
                ),
                // Older paginated item-only run-1 (no boundary in page) at t=1000
                ThreadFeedItem(
                    id = "s1-old", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old Paginated Agent", body = "",
                    timestampLabel = "5m", runId = "run-1", createdAtEpochMs = 1_000L,
                    subagent = SubagentCallPayload(
                        subagentId = "sa-old-page",
                        title = "Old Paginated Agent",
                        status = SubagentRunStatus.COMPLETED,
                        startedAtEpochMs = 1_000L,
                        completedAtEpochMs = 1_500L,
                    ),
                ),
            ),
        )

        val sections = projectThreadAgentsSheetSections(parentRef, snapshot, ws, meta)
        assertEquals("run-2 must have exactly 2 coalesced subagents (sa-switch + thr_remote_persisted)", 2, sections.subagents.size)
        val switched = sections.subagents.single { it.id == "sa-switch" }
        assertEquals(SubagentStatus.COMPLETED, switched.status)
        assertEquals("Inspect the demo", switched.label)
        assertEquals("thr_sub_1", switched.childThreadId)
        assertEquals(9_000L, switched.updatedAtMs)
        val remotePersisted = sections.subagents.single { it.childThreadId == "thr_remote_persisted" }
        assertEquals("run-2", remotePersisted.runId)
        assertEquals("Linux Box", remotePersisted.remoteHost)

        // Queued unstarted run-3 must NOT hide run-2's finished pill; paginated run-1 must NOT outrank run-2!
        val pill = deriveAgentsCapsulePill(sections)
        assertNotNull("Queued unstarted boundary must not hide finished run-2 pill", pill)
        assertEquals("2 done", pill!!.label)

        // Render through ThreadAgentsSheetContent (proves zero duplicate LazyColumn key crash!)
        val sheetController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            sheetController.get().setContent {
                GoatNativeTheme(darkTheme = false) {
                    ThreadAgentsSheetContent(subagents = sections.allEntries, onClose = {})
                }
            }
            ShadowLooper.idleMainLooper()
            val root = findViewRoot(sheetController.get().window.decorView)
            assertNotNull(root)
        } finally {
            sheetController.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }

        // P1-2 via deriveThreadSubagentPill: older item-only run-1 (t=1000) + newer agentless boundary run-2 (t=8000) -> null!
        val agentlessNewerBoundary = listOf(
            ThreadRunBoundary("run-2", startedAtEpochMs = 8_000L, finishedAtEpochMs = 9_000L),
        )
        val oldItemOnly = listOf(
            ThreadFeedItem(
                id = "s1-only", kind = ThreadMessageKind.SUBAGENT, authorLabel = "Old", body = "",
                timestampLabel = "5m", runId = "run-1", createdAtEpochMs = 1_000L,
                subagent = SubagentCallPayload("sa-old", "Old", SubagentRunStatus.COMPLETED, startedAtEpochMs = 1_000L, completedAtEpochMs = 1_500L),
            ),
        )
        assertNull(
            "Newer agentless boundary run-2 (t=8000) must supersede older item-only run-1 (t=1000)",
            deriveThreadSubagentPill(oldItemOnly, runBoundaries = agentlessNewerBoundary, isStreaming = false),
        )

        // P3-1: Organized/detached cross-machine task.create child remains listable in Threads List (RN threadListV2.ts:380)
        val organizedRemoteTask = sampleThread("thr_org_remote", envId = "peer-1", updated = 600)
        val orgMeta = mapOf(
            organizedRemoteTask.id to ThreadListItemMetadata(
                threadId = organizedRemoteTask.id,
                environmentId = "peer-1",
                launchedByKind = "launch",
                launchedByVia = "delegate_task",
                rawLaunchedByThreadId = "thr_root",
                rawLaunchedByEnvironmentId = "env-hub",
                launchedByDetached = true,
                isRemoteDelegatedChild = false,
            ),
        )
        val orgPartition = buildThreadListV2Partition(
            ThreadListV2Input(threads = listOf(organizedRemoteTask), metadataByThreadId = orgMeta),
        )
        assertTrue(
            "Organized/detached remote task.create child must stay visible matching RN",
            orgPartition.visibleThreads.any { it.id == organizedRemoteTask.id },
        )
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
}
